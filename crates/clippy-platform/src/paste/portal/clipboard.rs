use super::Command;
use crate::clipboard::offer::{limit, Offer as Payload, HTML, PNG, TEXT};
use crate::clipboard::{Content, ImageData, Snapshot};
use anyhow::{anyhow, bail, ensure, Context, Result};
use ashpd::desktop::clipboard::{Clipboard, SelectionOwnerChanged, SetSelectionOptions};
use ashpd::desktop::remote_desktop::RemoteDesktop;
use ashpd::desktop::Session;
use clippy_core::clipboard::strip_html_tags;
use futures_util::StreamExt;
use std::{
    io::ErrorKind,
    os::fd::OwnedFd,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
        Arc,
    },
    time::Duration,
};
use tokio::{net::unix::pipe, sync::mpsc::Sender, time::timeout};
use zbus::{proxy::SignalStream, zvariant::OwnedObjectPath};

const READ_TIME: Duration = Duration::from_secs(2);
const SIGNAL_TIME: Duration = Duration::from_secs(1);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn has_concealed_mime(mimes: &[String]) -> bool {
    mimes
        .iter()
        .any(|mime| mime.eq_ignore_ascii_case("x-kde-passwordManagerHint"))
}

#[derive(Clone)]
pub(crate) struct Client {
    commands: Sender<Command>,
    generation: Arc<AtomicU64>,
    concealed: Arc<AtomicBool>,
}

impl Client {
    pub(super) fn new(
        commands: Sender<Command>,
        generation: Arc<AtomicU64>,
        concealed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            commands,
            generation,
            concealed,
        }
    }

    pub(crate) fn generation(&self) -> Option<u64> {
        let value = self.generation.load(Ordering::Acquire);
        (value != 0).then_some(value)
    }

    pub(crate) fn is_concealed(&self) -> bool {
        self.concealed.load(Ordering::Acquire)
    }

    pub(crate) fn read(&self) -> Result<Option<Content>> {
        self.call(Request::Read)?
            .map(|read| read.payload.decode())
            .transpose()
    }

    pub(crate) fn snapshot(&self) -> Result<Option<Snapshot>> {
        self.call(Request::Read)?
            .map(|read| {
                // 只复用本会话已确认的编码，外部图片仍校验像素后标准化。
                if let (true, Payload::Png(png)) = (read.owned, read.payload.as_ref()) {
                    return Ok(Snapshot::PublishedPng(png.clone()));
                }
                read.payload.decode().map(Snapshot::Decoded)
            })
            .transpose()
    }

    pub(crate) fn write(&self, content: Content) -> Result<()> {
        self.publish(Payload::encode(content)?)
    }

    pub(crate) fn write_image(&self, image: ImageData<'_>) -> Result<()> {
        self.publish(Payload::encode_image(image)?)
    }

    fn publish(&self, payload: Payload) -> Result<()> {
        payload.validate()?;
        self.call(|reply| Request::Publish(payload, reply))
    }

    fn call<T>(&self, request: impl FnOnce(Reply<T>) -> Request) -> Result<T> {
        ensure!(
            self.generation().is_some(),
            "Wayland clipboard permission is closed"
        );
        let (send, receive) = mpsc::sync_channel(1);
        self.commands
            .try_send(Command::Clipboard(request(send)))
            .map_err(|_| anyhow!("The Wayland clipboard is busy or closed"))?;
        receive
            .recv()
            .context("The Wayland clipboard service closed")?
    }
}

type Reply<T> = SyncSender<Result<T>>;

pub(super) struct ReadResult {
    payload: Arc<Payload>,
    owned: bool,
}

pub(super) enum Request {
    Read(Reply<Option<ReadResult>>),
    Publish(Payload, Reply<()>),
}

impl Request {
    pub(super) fn closed(self) {
        let error = anyhow!("Wayland clipboard permission is closed");
        match self {
            Self::Read(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Publish(_, reply) => {
                let _ = reply.send(Err(error));
            }
        }
    }
}

enum Selection {
    External(Vec<String>),
    Local(Arc<Payload>),
}

pub(super) enum Event {
    Closed,
    Owner(SelectionOwnerChanged),
    Transfer(String, u32),
}

pub(super) struct Binding {
    proxy: Clipboard,
    events: SignalStream<'static>,
    closed: SignalStream<'static>,
    path: OwnedObjectPath,
    generation: Arc<AtomicU64>,
    concealed: Arc<AtomicBool>,
    selection: Selection,
}

impl Binding {
    pub(super) async fn prepare(
        connection: zbus::Connection,
        session: &Session<RemoteDesktop>,
        generation: Arc<AtomicU64>,
        concealed: Arc<AtomicBool>,
    ) -> Result<Self> {
        let proxy = Clipboard::with_connection(connection.clone()).await?;
        let (path, closed) = super::subscribe_session_closed(&connection, session).await?;
        // 在 Start 前订阅，保留系统报告的初始所有者。
        let events = proxy.receive_all_signals().await?;
        proxy.request(session, Default::default()).await?;
        concealed.store(false, Ordering::Release);
        Ok(Self {
            proxy,
            events,
            closed,
            path,
            generation,
            concealed,
            selection: Selection::External(Vec::new()),
        })
    }

    pub(super) fn advance(&self) {
        self.generation.store(
            NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            Ordering::Release,
        );
    }

    pub(super) async fn next(&mut self) -> Event {
        next_event(&mut self.events, &mut self.closed, &self.path).await
    }

    pub(super) async fn observe(&mut self, session: &Session<RemoteDesktop>, event: Event) {
        match event {
            Event::Closed => {
                self.concealed.store(false, Ordering::Release);
                self.generation.store(0, Ordering::Release);
            }
            Event::Owner(owner) if owner.session_is_owner() != Some(true) => {
                let mimes = owner.mime_types().to_vec();
                self.concealed
                    .store(has_concealed_mime(&mimes), Ordering::Release);
                self.selection = Selection::External(mimes);
                self.advance();
            }
            Event::Owner(_) => {}
            Event::Transfer(mime, serial) => self.transfer(session, &mime, serial).await,
        }
    }

    pub(super) async fn command(&mut self, session: &Session<RemoteDesktop>, request: Request) {
        match request {
            Request::Read(reply) => {
                let _ = reply.send(self.read(session).await);
            }
            Request::Publish(payload, reply) => {
                let result = self.publish(session, payload).await;
                if result.is_err() {
                    // 写入能否生效已不可确认，迟到的所有者事件不能用于下一次发布。
                    self.generation.store(0, Ordering::Release);
                }
                let _ = reply.send(result);
            }
        }
    }

    async fn read(&mut self, session: &Session<RemoteDesktop>) -> Result<Option<ReadResult>> {
        let mimes = match &self.selection {
            Selection::Local(payload) => {
                return Ok(Some(ReadResult {
                    payload: payload.clone(),
                    owned: true,
                }));
            }
            Selection::External(mimes) => mimes,
        };
        let outcome = tokio::select! {
            biased;
            notice = next_event(&mut self.events, &mut self.closed, &self.path) => Err(notice),
            result = timeout(READ_TIME, read_external(&self.proxy, session, mimes)) => Ok(result),
        };
        match outcome {
            Ok(result) => Ok(result
                .context("Reading the Wayland clipboard timed out")??
                .map(|payload| ReadResult {
                    payload: Arc::new(payload),
                    owned: false,
                })),
            Err(notice) => {
                self.observe(session, notice).await;
                // 调用方以原代次丢弃读结果，等下一次所有者一致的读取。
                bail!("Wayland clipboard changed while reading")
            }
        }
    }

    async fn publish(&mut self, session: &Session<RemoteDesktop>, payload: Payload) -> Result<()> {
        let options = SetSelectionOptions::default().set_mime_types(payload.types());
        timeout(SIGNAL_TIME, self.proxy.set_selection(session, options))
            .await
            .context("Publishing the Wayland clipboard timed out")??;
        // 等同一个会话的所有者确认，旧所有者的通知不能作为本次复制成功。
        timeout(SIGNAL_TIME, async {
            loop {
                match self.next().await {
                    Event::Closed => {
                        self.concealed.store(false, Ordering::Release);
                        self.generation.store(0, Ordering::Release);
                        bail!("Wayland clipboard permission is closed");
                    }
                    Event::Owner(owner) if owner.session_is_owner() == Some(true) => {
                        self.concealed.store(false, Ordering::Release);
                        self.selection = Selection::Local(Arc::new(payload));
                        self.advance();
                        return Ok(());
                    }
                    notice => self.observe(session, notice).await,
                }
            }
        })
        .await
        .context("The desktop did not confirm the clipboard selection")?
    }

    async fn transfer(&self, session: &Session<RemoteDesktop>, mime: &str, serial: u32) {
        let bytes = match &self.selection {
            Selection::Local(payload) => payload.bytes(mime),
            Selection::External(_) => None,
        };
        let sent = if let Some(bytes) = bytes {
            matches!(
                timeout(READ_TIME, async {
                    let descriptor = self.proxy.selection_write(session, serial).await?;
                    write_pipe(descriptor.into(), bytes).await
                })
                .await,
                Ok(Ok(()))
            )
        } else {
            false
        };
        let _ = timeout(
            SIGNAL_TIME,
            self.proxy.selection_write_done(session, serial, sent),
        )
        .await;
    }
}

async fn next_event(
    events: &mut SignalStream<'static>,
    closed: &mut SignalStream<'static>,
    path: &OwnedObjectPath,
) -> Event {
    loop {
        let message = tokio::select! {
            biased;
            _ = closed.next() => return Event::Closed,
            signal = events.next() => match signal {
                Some(message) => message,
                None => return Event::Closed,
            },
        };
        let body = message.body();
        match message.header().member().map(|name| name.as_str()) {
            Some("SelectionOwnerChanged") => {
                if let Ok((owner, options)) =
                    body.deserialize::<(OwnedObjectPath, SelectionOwnerChanged)>()
                {
                    if &owner == path {
                        return Event::Owner(options);
                    }
                }
            }
            Some("SelectionTransfer") => {
                if let Ok((owner, mime, serial)) =
                    body.deserialize::<(OwnedObjectPath, String, u32)>()
                {
                    if &owner == path {
                        return Event::Transfer(mime, serial);
                    }
                }
            }
            _ => {}
        }
    }
}

async fn read_external(
    clipboard: &Clipboard,
    session: &Session<RemoteDesktop>,
    mimes: &[String],
) -> Result<Option<Payload>> {
    let has = |mime: &str| mimes.iter().any(|offered| offered == mime);
    let text = match TEXT.into_iter().find(|mime| has(mime)) {
        Some(mime) => Some(String::from_utf8(
            read_format(clipboard, session, mime).await?,
        )?),
        None => None,
    }
    .filter(|text| !text.is_empty());
    if has(HTML) {
        let html = String::from_utf8(read_format(clipboard, session, HTML).await?)?;
        if !html.is_empty() {
            let text = text.unwrap_or_else(|| strip_html_tags(&html));
            return Ok(Some(Payload::Html { html, text }));
        }
    }
    if let Some(text) = text {
        return Ok(Some(Payload::Text(text)));
    }
    if has(PNG) {
        let png = read_format(clipboard, session, PNG).await?;
        return Ok((!png.is_empty()).then(|| Payload::Png(Arc::new(png))));
    }
    Ok(None)
}

async fn read_format(
    clipboard: &Clipboard,
    session: &Session<RemoteDesktop>,
    mime: &str,
) -> Result<Vec<u8>> {
    let pipe =
        pipe::Receiver::from_owned_fd(clipboard.selection_read(session, mime).await?.into())?;
    let mut data = Vec::new();
    let mut chunk = [0; 16 * 1024];
    loop {
        pipe.readable().await?;
        let count = match pipe.try_read(&mut chunk) {
            Err(error) if error.kind() == ErrorKind::WouldBlock => continue,
            result => result?,
        };
        if count == 0 {
            return Ok(data);
        }
        ensure!(
            data.len() + count <= limit(mime),
            "Clipboard data exceeds its size limit"
        );
        data.extend_from_slice(&chunk[..count]);
    }
}

async fn write_pipe(descriptor: OwnedFd, mut bytes: &[u8]) -> Result<()> {
    let pipe = pipe::Sender::from_owned_fd(descriptor)?;
    while !bytes.is_empty() {
        pipe.writable().await?;
        let count = match pipe.try_write(bytes) {
            Err(error) if error.kind() == ErrorKind::WouldBlock => continue,
            result => result?,
        };
        ensure!(count != 0, "Clipboard pipe closed while writing");
        bytes = &bytes[count..];
    }
    Ok(())
}
