use anyhow::{ensure, Result};
use clippy_core::clipboard::validate_image_layout;
use image::RgbaImage;
use std::{
    sync::{
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
mod clock;
pub mod desktop;
#[cfg(target_os = "linux")]
pub mod gnome;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
mod latest;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::appkit_window_number;
#[cfg(all(target_os = "macos", feature = "macos-recording-audio"))]
pub use macos::audio as macos_audio;
#[cfg(any(target_os = "macos", test))]
mod macos_frame;
#[cfg(target_os = "linux")]
pub mod pipewire_frame;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod screencast;
#[cfg(target_os = "linux")]
mod screencast_stream;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod wayland_outputs;
pub mod window_pick;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub(crate) use x11::Monitor as X11Monitor;

#[cfg(target_os = "linux")]
pub use portal::system_screenshot;

/// 截图选区首次冻结所使用的后端。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Backend {
    Windows,
    Macos,
    X11,
    Mutter,
    Wlroots,
    ScreenCastPortal,
}

pub(crate) fn backend_hint() -> Option<Backend> {
    #[cfg(target_os = "windows")]
    return Some(Backend::Windows);
    #[cfg(target_os = "macos")]
    return Some(Backend::Macos);
    #[cfg(target_os = "linux")]
    linux::backend_hint()
}

pub(crate) fn probe_backend() -> Option<Backend> {
    let hint = backend_hint();
    #[cfg(target_os = "linux")]
    if hint.is_none() && crate::session::is_wayland() {
        return wayland::probe_backend().ok();
    }
    hint
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DesktopRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
pub struct FrozenPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl From<RgbaImage> for FrozenPixels {
    fn from(image: RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            rgba: Arc::from(image.into_raw()),
        }
    }
}

pub struct FrozenOutput {
    pub output: CaptureOutput,
    pub pixels: FrozenPixels,
}

impl FrozenOutput {
    fn new(name: String, geometry: DesktopRect, pixels: FrozenPixels, origin: Origin) -> Self {
        Self {
            output: CaptureOutput {
                name,
                geometry,
                size: (pixels.width, pixels.height),
                origin,
                #[cfg(target_os = "linux")]
                handoff: None,
            },
            pixels,
        }
    }
}

pub struct FrozenCapture {
    pub outputs: Vec<FrozenOutput>,
    pub output_count: usize,
}

impl FrozenCapture {
    fn direct(outputs: Vec<FrozenOutput>) -> Self {
        Self {
            output_count: outputs.len(),
            outputs,
        }
    }

    pub fn uses_portal(&self) -> bool {
        self.outputs.iter().any(|frame| frame.output.uses_portal())
    }
}

#[derive(Clone)]
enum Origin {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Native(u32),
    #[cfg(target_os = "linux")]
    X11(X11Monitor),
    #[cfg(target_os = "linux")]
    Mutter,
    #[cfg(target_os = "linux")]
    Wayland,
}

/// 冻结帧对应的显示器。宿主可以释放像素缓冲，继续持有显示器身份和一次性授权。
pub struct CaptureOutput {
    name: String,
    geometry: DesktopRect,
    size: (u32, u32),
    origin: Origin,
    #[cfg(target_os = "linux")]
    handoff: Option<wayland::PortalHandoff>,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MacControlWindow(std::num::NonZeroU32);

#[cfg(target_os = "macos")]
impl MacControlWindow {
    pub fn supported() -> bool {
        macos::stream_supported()
    }

    pub fn from_handle(handle: raw_window_handle::WindowHandle<'_>) -> Result<Self> {
        let raw_window_handle::RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            anyhow::bail!("Recording control requires an AppKit window");
        };
        appkit_window_number(handle.ns_view).map(Self)
    }
}

impl CaptureOutput {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn geometry(&self) -> DesktopRect {
        self.geometry
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn uses_portal(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.handoff.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    pub fn select(self, bounds: [f32; 4]) -> Result<Region> {
        pixel_rect(self.size.0, self.size.1, bounds)?;
        Ok(Region {
            output: self,
            bounds,
            #[cfg(target_os = "macos")]
            excluded_controls: Vec::new(),
        })
    }
}

pub struct Region {
    output: CaptureOutput,
    bounds: [f32; 4],
    #[cfg(target_os = "macos")]
    excluded_controls: Vec<MacControlWindow>,
}

impl Region {
    pub fn output_name(&self) -> &str {
        self.output.name()
    }

    pub fn geometry(&self) -> DesktopRect {
        self.output.geometry()
    }

    pub fn source_size(&self) -> (u32, u32) {
        self.output.size()
    }

    pub fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    pub fn overlay_closed(&mut self, _closed: std::time::Instant) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(handoff) = &mut self.output.handoff {
            handoff.overlay_closed(_closed)?;
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn native_id(&self) -> u32 {
        let Origin::Native(id) = self.output.origin;
        id
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) fn native_monitor(&self) -> Result<xcap::Monitor> {
        resolve_native_monitor(self.native_id(), self.geometry())
    }

    #[cfg(target_os = "macos")]
    pub fn exclude_recording_control(&mut self, control: MacControlWindow) {
        self.exclude_control_window(control);
    }

    #[cfg(target_os = "macos")]
    pub fn exclude_control_window(&mut self, control: MacControlWindow) {
        if !self.excluded_controls.contains(&control) {
            self.excluded_controls.push(control);
        }
    }

    pub fn is_polling_source(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            if self.output.handoff.is_some() {
                return false;
            }
            match &self.output.origin {
                Origin::X11(_) => true,
                Origin::Mutter => false,
                Origin::Wayland => !crate::session::is_kde(),
            }
        }
        #[cfg(not(target_os = "linux"))]
        false
    }
}

#[derive(Debug)]
pub struct ScreenSharingCancelled;

impl std::fmt::Display for ScreenSharingCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Screen sharing cancelled")
    }
}

impl std::error::Error for ScreenSharingCancelled {}

#[derive(Clone, Default)]
pub struct RegionCancellation {
    reader: Arc<Mutex<Option<SyncSender<RegionCommand>>>>,
    #[cfg(target_os = "linux")]
    signal: tokio::sync::watch::Sender<bool>,
    #[cfg(target_os = "macos")]
    signal: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_os = "windows")]
    signal: Arc<windows::Cancellation>,
}

impl RegionCancellation {
    pub fn cancel(&self) {
        #[cfg(target_os = "linux")]
        self.signal.send_replace(true);
        #[cfg(target_os = "macos")]
        self.signal
            .store(true, std::sync::atomic::Ordering::Release);
        #[cfg(target_os = "windows")]
        self.signal.cancel();
        if let Some(reader) = self.reader.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = reader.try_send(RegionCommand::Stop);
        }
    }

    fn register_reader(&self, commands: SyncSender<RegionCommand>) -> Result<RegisteredReader> {
        let mut reader = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        self.check_active()?;
        ensure!(reader.is_none(), "A capture reader is already active");
        *reader = Some(commands);
        Ok(RegisteredReader(Arc::clone(&self.reader)))
    }

    #[cfg(target_os = "macos")]
    fn check_recording_start(&self) -> Result<()> {
        ensure!(
            !self.signal.load(std::sync::atomic::Ordering::Acquire),
            "Recording cancelled"
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    async fn cancelled(&self) {
        let mut signal = self.signal.subscribe();
        let _ = signal.wait_for(|cancelled| *cancelled).await;
    }

    pub fn is_cancelled(&self) -> bool {
        self.check_active().is_err()
    }

    fn check_active(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            ensure!(!*self.signal.borrow(), ScreenSharingCancelled);
            Ok(())
        }
        #[cfg(target_os = "macos")]
        return self.check_recording_start();
        #[cfg(target_os = "windows")]
        self.signal.check_active()
    }
}

struct RegisteredReader(Arc<Mutex<Option<SyncSender<RegionCommand>>>>);

impl Drop for RegisteredReader {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameTime {
    Native(Instant),
    Observed(Instant),
}

impl FrameTime {
    pub fn instant(self) -> Instant {
        match self {
            Self::Native(time) | Self::Observed(time) => time,
        }
    }
}

pub struct RegionFrame {
    pub pixels: RgbaImage,
    pub time: FrameTime,
}

impl RegionFrame {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn observed(pixels: RgbaImage, observed_at: Instant) -> Self {
        Self {
            pixels,
            time: FrameTime::Observed(observed_at),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FrameDemand {
    Latest,
    New,
}

type Reader<'a> = dyn FnMut(FrameDemand) -> Result<Option<RegionFrame>> + 'a;

enum RegionCommand {
    Read {
        demand: FrameDemand,
        reply: SyncSender<Result<Option<RegionFrame>>>,
    },
    Stop,
}

pub struct RegionReader {
    cancellation: RegionCancellation,
    commands: SyncSender<RegionCommand>,
    thread: Option<JoinHandle<()>>,
    polling: bool,
}

impl RegionReader {
    pub fn open(region: Region, cancellation: RegionCancellation) -> Result<Self> {
        let polling = region.is_polling_source();
        let (commands, requests) = mpsc::sync_channel(1);
        let (ready, started) = mpsc::sync_channel(1);
        let registered = cancellation.register_reader(commands.clone())?;
        let worker_signal = cancellation.clone();
        let thread = thread::Builder::new()
            .name("clippy-region-source".into())
            .spawn(move || {
                let _registered = registered;
                let mut ready = Some(ready);
                let result = with_region_reader(region, &worker_signal, |read| {
                    worker_signal.check_active()?;
                    ready.take().expect("采集源只打开一次").send(Ok(()))?;
                    while let Ok(RegionCommand::Read { demand, reply }) = requests.recv() {
                        let frame = worker_signal.check_active().and_then(|()| read(demand));
                        let active = worker_signal.check_active();
                        let stopped = active.is_err();
                        if reply.send(active.and(frame)).is_err() || stopped {
                            break;
                        }
                    }
                    Ok(())
                });
                if let Some(ready) = ready {
                    let _ = ready.send(result);
                }
            })?;
        if let Err(error) = started.recv()? {
            let _ = thread.join();
            return Err(error);
        }
        Ok(Self {
            cancellation,
            commands,
            thread: Some(thread),
            polling,
        })
    }

    pub fn is_polling(&self) -> bool {
        self.polling
    }

    pub fn read(&mut self) -> Result<RgbaImage> {
        Ok(self
            .read_with(FrameDemand::Latest)?
            .expect("取图需要最近画面")
            .pixels)
    }

    pub fn read_new(&mut self) -> Result<Option<RegionFrame>> {
        self.read_with(FrameDemand::New)
    }

    fn read_with(&mut self, demand: FrameDemand) -> Result<Option<RegionFrame>> {
        self.cancellation.check_active()?;
        let (reply, image) = mpsc::sync_channel(1);
        self.commands.send(RegionCommand::Read { demand, reply })?;
        image.recv()?
    }
}

impl Drop for RegionReader {
    fn drop(&mut self) {
        let _ = self.commands.try_send(RegionCommand::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn with_region_reader<T>(
    region: Region,
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    #[cfg(target_os = "linux")]
    return linux::with_region(region, cancellation, consume);
    #[cfg(target_os = "windows")]
    return windows::with_region(region, &cancellation.signal, consume);
    #[cfg(target_os = "macos")]
    macos::with_region(region, cancellation, consume)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn resolve_native_monitor(id: u32, geometry: DesktopRect) -> Result<xcap::Monitor> {
    // macOS 的显示名称来自型号，同型号屏幕也会共用此名称。
    let monitor = select_native_display(xcap::Monitor::all()?, id, |monitor| monitor.id().ok())?;
    ensure!(
        (monitor.x()?, monitor.y()?) == (geometry.x, geometry.y),
        "Capture output changed position"
    );
    Ok(monitor)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn select_native_display<T>(
    displays: impl IntoIterator<Item = T>,
    id: u32,
    display_id: impl Fn(&T) -> Option<u32>,
) -> Result<T> {
    displays
        .into_iter()
        .find(|display| display_id(display) == Some(id))
        .ok_or_else(|| anyhow::anyhow!("Capture output is unavailable"))
}

#[cfg(target_os = "linux")]
fn gnome_region(
    geometry: DesktopRect,
    source_size: (u32, u32),
    bounds: [f32; 4],
) -> Result<(DesktopRect, [f32; 4], (u32, u32))> {
    // 缩放屏保留整屏流，避免把源像素边界再次舍入为 Mutter 的逻辑坐标。
    if source_size != (geometry.width, geometry.height) {
        return Ok((geometry, bounds, source_size));
    }
    let area = offset_rect(
        geometry,
        pixel_rect(geometry.width, geometry.height, bounds)?,
    )?;
    Ok((area, [0.0, 0.0, 1.0, 1.0], (area.width, area.height)))
}

#[cfg(target_os = "linux")]
pub(crate) fn x11_region_rect(geometry: DesktopRect, bounds: [f32; 4]) -> Result<DesktopRect> {
    offset_rect(
        geometry,
        pixel_rect(geometry.width, geometry.height, bounds)?,
    )
}

#[cfg(target_os = "linux")]
fn offset_rect(geometry: DesktopRect, [left, top, right, bottom]: [u32; 4]) -> Result<DesktopRect> {
    Ok(DesktopRect {
        x: geometry
            .x
            .checked_add(i32::try_from(left)?)
            .ok_or_else(|| anyhow::anyhow!("Capture region x overflow"))?,
        y: geometry
            .y
            .checked_add(i32::try_from(top)?)
            .ok_or_else(|| anyhow::anyhow!("Capture region y overflow"))?,
        width: right - left,
        height: bottom - top,
    })
}

impl FrozenPixels {
    pub fn crop(&self, left: f32, top: f32, right: f32, bottom: f32) -> Result<RgbaImage> {
        crop_rgba(
            &self.rgba,
            self.width,
            self.height,
            [left, top, right, bottom],
        )
    }
}

/// 裁剪已验证布局的连续 RGBA 帧，使采集和 UI 缓冲共享同一套映射。
pub fn crop_rgba(rgba: &[u8], width: u32, height: u32, bounds: [f32; 4]) -> Result<RgbaImage> {
    let [left, top, right, bottom] = pixel_rect(width, height, bounds)?;
    let mut pixels = Vec::with_capacity((right - left) as usize * (bottom - top) as usize * 4);
    let stride = width as usize * 4;
    for y in top..bottom {
        let row = y as usize * stride;
        pixels.extend_from_slice(&rgba[row + left as usize * 4..row + right as usize * 4]);
    }
    Ok(RgbaImage::from_raw(right - left, bottom - top, pixels).expect("已经按 RGBA 选区逐行拷贝"))
}

/// 覆盖层坐标按窗口宽高归一化，选区始终映射到冻结帧的源像素。
pub fn pixel_rect(width: u32, height: u32, bounds: [f32; 4]) -> Result<[u32; 4]> {
    ensure!(
        bounds.iter().all(|value| value.is_finite()),
        "Invalid screenshot selection"
    );
    let source_edge = |fraction: f32, extent: u32| {
        let extent = extent as f32;
        let pixel = fraction * extent;
        let integer = pixel.round();
        // 若边缘与整数源像素的归一化值相同，往返运算后的误差不能扩展选区。
        if integer / extent == fraction {
            integer
        } else {
            pixel
        }
    };
    let [x1, y1, x2, y2] = bounds.map(|value| value.clamp(0.0, 1.0));
    let left = source_edge(x1.min(x2), width).floor() as u32;
    let top = source_edge(y1.min(y2), height).floor() as u32;
    let right = source_edge(x1.max(x2), width).ceil() as u32;
    let bottom = source_edge(y1.max(y2), height).ceil() as u32;
    ensure!(
        x1 != x2 && y1 != y2 && right > left && bottom > top,
        "Empty screenshot selection"
    );
    Ok([left, top, right, bottom])
}

pub fn freeze() -> Result<Vec<FrozenOutput>> {
    #[cfg(target_os = "linux")]
    let outputs = linux::freeze()?;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let outputs = native_freeze()?;
    validate_outputs(&outputs)?;
    Ok(outputs)
}

// 回调交付冻结图后，后台线程继续持有可移交的 Portal 会话，直到选区确认或放弃。
pub fn freeze_selection(
    cancellation: &RegionCancellation,
    publish: impl FnOnce(Result<FrozenCapture>),
) {
    if let Err(error) = cancellation.check_active() {
        return publish(Err(error));
    }
    #[cfg(target_os = "linux")]
    if crate::session::is_wayland() {
        return wayland::freeze_selection(cancellation, publish);
    }
    publish(freeze().and_then(|outputs| {
        cancellation.check_active()?;
        Ok(FrozenCapture::direct(outputs))
    }));
}

/// 查询当前 Wayland 会话各显示器的逻辑矩形（用于跨屏浮窗定位与钳位）。
#[cfg(target_os = "linux")]
pub fn wayland_logical_monitors() -> Vec<DesktopRect> {
    if !crate::session::is_wayland() {
        return Vec::new();
    }
    wayland_outputs::Registry::connect()
        .and_then(wayland_outputs::Registry::displays)
        .map(|displays| {
            displays
                .into_iter()
                .map(|display| display.geometry)
                .collect()
        })
        .unwrap_or_default()
}

fn validate_outputs(outputs: &[FrozenOutput]) -> Result<()> {
    ensure!(!outputs.is_empty(), "No display available");
    for output in outputs {
        let pixels = &output.pixels;
        validate_image_layout(
            pixels.width as usize,
            pixels.height as usize,
            pixels.rgba.len(),
        )
        .map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn native_freeze() -> Result<Vec<FrozenOutput>> {
    xcap::Monitor::all()?
        .iter()
        .map(|monitor| {
            let image = monitor.capture_image()?;
            #[cfg(target_os = "macos")]
            let (width, height) = (monitor.width()?, monitor.height()?);
            #[cfg(target_os = "windows")]
            let (width, height) = image.dimensions();
            Ok(FrozenOutput::new(
                monitor.name()?,
                DesktopRect {
                    x: monitor.x()?,
                    y: monitor.y()?,
                    width,
                    height,
                },
                image.into(),
                Origin::Native(monitor.id()?),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn cancellation_wakes_an_idle_region_worker() {
        let signal = RegionCancellation::default();
        let (sender, receiver) = mpsc::sync_channel(1);
        let _registration = signal.register_reader(sender).unwrap();
        signal.cancel();
        assert!(matches!(
            receiver.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(RegionCommand::Stop)
        ));
        assert!(signal.register_reader(mpsc::sync_channel(1).0).is_err());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn native_resume_selects_the_original_id_with_two_displays_of_the_same_model() {
        let displays = [(11, "Display #42"), (12, "Display #42")];
        let frame = FrozenOutput::new(
            displays[1].1.to_owned(),
            DesktopRect {
                x: -4,
                y: 0,
                width: 4,
                height: 2,
            },
            RgbaImage::new(8, 4).into(),
            Origin::Native(displays[1].0),
        );
        let region = frame.output.select([0.5, 0.0, 1.0, 1.0]).unwrap();
        assert_eq!(region.source_size(), (8, 4));
        assert_eq!(region.geometry().x, -4);
        assert_eq!(
            super::select_native_display(displays, region.native_id(), |display| Some(display.0))
                .unwrap(),
            (12, "Display #42")
        );
        assert!(
            super::select_native_display([displays[0]], 12, |display| Some(display.0)).is_err()
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn cancelled_region_reader_stops_before_resolving_the_monitor() {
        let frame = FrozenOutput::new(
            "Fixture".into(),
            DesktopRect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            RgbaImage::new(2, 2).into(),
            Origin::Native(u32::MAX),
        );
        let region = frame.output.select([0.0, 0.0, 1.0, 1.0]).unwrap();
        let cancel = RegionCancellation::default();
        cancel.clone().cancel();
        let error = RegionReader::open(region, cancel)
            .err()
            .expect("取消后不能打开显示器");
        assert_eq!(error.to_string(), "Capture cancelled");
    }
    use super::*;
    use image::Rgba;

    #[test]
    fn crops_drag_in_either_direction_to_exact_source_pixels() {
        let picture = RgbaImage::from_fn(7, 11, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let pixels = FrozenPixels::from(picture);
        let crop = pixels.crop(0.7, 0.7, 0.2, -0.05).unwrap();
        assert_eq!(crop.dimensions(), (4, 8));
        assert_eq!(crop.get_pixel(0, 0).0, [1, 0, 0, 255]);
        assert_eq!(crop.get_pixel(3, 7).0, [4, 7, 0, 255]);
        assert!(pixels.crop(0.5, 0.4, 0.5, 0.7).is_err());
    }

    #[test]
    fn integer_source_edges_survive_overlay_normalization() {
        let bounds = [50.0 / 600.0, 40.0 / 800.0, 240.0 / 600.0, 240.0 / 800.0];
        assert_eq!(pixel_rect(1200, 1600, bounds).unwrap(), [100, 80, 480, 480]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gnome_region_maps_unscaled_pixels_and_preserves_scaled_cropping() {
        let output = DesktopRect {
            x: -1920,
            y: -1080,
            width: 1920,
            height: 1080,
        };
        let bounds = [0.75, 0.75, 0.25, 0.25];
        let (area, crop, frame_size) = gnome_region(output, (1920, 1080), bounds).unwrap();
        assert_eq!(
            area,
            DesktopRect {
                x: -1440,
                y: -810,
                width: 960,
                height: 540,
            }
        );
        assert_eq!(crop, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(frame_size, (960, 540));
        assert_eq!(
            gnome_region(output, (2880, 1620), bounds).unwrap(),
            (output, bounds, (2880, 1620)),
        );
    }
}
