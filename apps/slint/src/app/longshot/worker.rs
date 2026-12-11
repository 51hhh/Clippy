use super::{capture, feedback, send, Command, Message};
use crate::locale::{message, tr};
use anyhow::Result;
use clippy_capture::longshot::{LongshotStreamTracker, StreamEvent, TrackingState};
use clippy_platform::capture::{Region, RegionCancellation, RegionReader};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::{Duration, Instant},
};

const POLL_ACTIVE_INTERVAL: Duration = Duration::from_millis(40);
const POLL_IDLE_INTERVAL: Duration = Duration::from_millis(110);
const ACTIVE_COOLDOWN: Duration = Duration::from_millis(300);

struct Worker {
    id: u64,
    cancellation: RegionCancellation,
    tracker: LongshotStreamTracker,
    reader: RegionReader,
    active_until: Option<Instant>,
    last_state: TrackingState,
    last_frames: usize,
    last_width: u32,
    last_height: u32,
}

pub(super) fn run(
    id: u64,
    region: Region,
    first: image::RgbaImage,
    cancellation: RegionCancellation,
    commands: Receiver<Command>,
) -> Result<()> {
    let tracker = LongshotStreamTracker::start(first, Instant::now())?;
    let initial = tracker.snapshot();
    let reader = RegionReader::open(region, cancellation.clone())?;
    let mut worker = Worker {
        id,
        cancellation,
        tracker,
        reader,
        active_until: None,
        last_state: TrackingState::Active,
        last_frames: initial.frame_count,
        last_width: initial.width,
        last_height: initial.total_height,
    };
    worker.publish(None, true)?;

    let mut pending_command: Option<Command> = None;
    loop {
        let mut disconnected = false;
        loop {
            let command = match pending_command.take() {
                Some(command) => command,
                None => match commands.try_recv() {
                    Ok(command) => command,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                },
            };
            if worker.handle_command(command)? {
                return Ok(());
            }
        }
        if disconnected || worker.cancellation.is_cancelled() {
            return Ok(());
        }

        if worker.reader.is_polling() {
            let now = Instant::now();
            let interval = if worker.active_until.is_some_and(|deadline| now < deadline) {
                POLL_ACTIVE_INTERVAL
            } else {
                POLL_IDLE_INTERVAL
            };
            match commands.recv_timeout(interval) {
                Ok(command) => {
                    pending_command = Some(command);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let frame = match worker.reader.read() {
                Ok(frame) => frame,
                Err(error) => {
                    if worker.cancellation.is_cancelled() {
                        return Ok(());
                    }
                    return Err(error);
                }
            };
            let now = Instant::now();
            let event = worker.tracker.observe_frame(frame, now);
            let ignored = matches!(event, StreamEvent::Ignored);
            worker.handle_stream_event(event, now)?;
            if ignored {
                let settled = worker.tracker.flush_settled(now);
                worker.handle_stream_event(settled, now)?;
            }
        } else {
            match worker.reader.read_new() {
                Ok(Some(frame)) => {
                    let now = Instant::now();
                    let event = worker.tracker.observe_frame(frame.pixels, now);
                    worker.handle_stream_event(event, now)?;
                }
                Ok(None) => {
                    let now = Instant::now();
                    let event = worker.tracker.flush_settled(now);
                    worker.handle_stream_event(event, now)?;
                }
                Err(error) => {
                    if worker.cancellation.is_cancelled() {
                        return Ok(());
                    }
                    return Err(error);
                }
            }
        }
    }
}

impl Worker {
    fn publish(&mut self, notice: Option<String>, with_preview: bool) -> Result<()> {
        let state = self.tracker.state();
        let snapshot = self.tracker.snapshot();
        self.last_state = state;
        self.last_frames = snapshot.frame_count;
        self.last_width = snapshot.width;
        self.last_height = snapshot.total_height;
        send(Message::Feedback(
            self.id,
            feedback(
                self.tracker.session(),
                state,
                self.tracker.can_undo(),
                notice,
                with_preview,
            )?,
        ));
        Ok(())
    }

    fn handle_stream_event(&mut self, event: StreamEvent, now: Instant) -> Result<()> {
        match event {
            StreamEvent::Pending { .. } => {
                self.active_until = Some(now + ACTIVE_COOLDOWN);
            }
            StreamEvent::Committed(_) | StreamEvent::Recovered(_) => {
                self.active_until = Some(now + ACTIVE_COOLDOWN);
                self.publish(Some(String::new()), true)?;
            }
            StreamEvent::Refreshed(_) | StreamEvent::Revisited(_) => {
                self.active_until = Some(now + ACTIVE_COOLDOWN);
                self.publish(None, true)?;
            }
            StreamEvent::TrackingLost => {
                self.active_until = Some(now + ACTIVE_COOLDOWN);
                if self.last_state != TrackingState::TrackingLost {
                    self.publish(None, false)?;
                }
            }
            StreamEvent::LimitReached => {
                self.active_until = None;
                if self.last_state != TrackingState::LimitReached {
                    self.publish(
                        Some(tr("Reached the scrolling capture size limit").to_owned()),
                        false,
                    )?;
                }
            }
            StreamEvent::Ignored => {
                let state = self.tracker.state();
                let snapshot = self.tracker.snapshot();
                if state != self.last_state
                    || snapshot.frame_count != self.last_frames
                    || snapshot.width != self.last_width
                    || snapshot.total_height != self.last_height
                {
                    self.publish(None, true)?;
                }
            }
        }
        Ok(())
    }

    fn handle_command(&mut self, command: Command) -> Result<bool> {
        match command {
            Command::Cancel => return Ok(true),
            Command::Undo => {
                let result = self.tracker.undo(Instant::now());
                match result {
                    Ok(_) => self.publish(Some(tr("Last frame removed").to_owned()), true)?,
                    Err(error) => self.publish(Some(format!("{error:#}")), false)?,
                }
            }
            Command::Finish => {
                let _ = self.tracker.flush_pending(Instant::now());
                send(Message::Finish(
                    self.id,
                    self.tracker.session().finish_pixels().map_err(Into::into),
                ));
                return Ok(true);
            }
            Command::Export(destination) => {
                let _ = self.tracker.flush_pending(Instant::now());
                send(Message::Export(
                    self.id,
                    destination,
                    self.tracker.session().finish_pixels().map_err(Into::into),
                ));
            }
            Command::Save(target) => {
                let _ = self.tracker.flush_pending(Instant::now());
                let result = self
                    .tracker
                    .session()
                    .finish_pixels()
                    .map_err(anyhow::Error::from)
                    .and_then(|image| capture::save_png(&image, &target))
                    .map(|path| message("Saved to {0}", &[&path.display()]));
                send(Message::Exported(self.id, result));
            }
        }
        Ok(false)
    }
}
