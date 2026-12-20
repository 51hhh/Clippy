use super::{clock::NativeClock, pixel_rect, FrameDemand, Reader, Region, RegionFrame};
use anyhow::{ensure, Result};
use std::sync::Mutex;
use xcap::WgcRegionCancel;

#[derive(Default)]
pub(super) struct Cancellation {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    cancelled: bool,
    reader: Option<WgcRegionCancel>,
}

#[derive(Debug)]
struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capture cancelled")
    }
}

impl std::error::Error for Cancelled {}

impl Cancellation {
    pub(super) fn cancel(&self) {
        let reader = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.cancelled = true;
            state.reader.take()
        };
        if let Some(reader) = reader {
            reader.cancel();
        }
    }

    pub(super) fn check_active(&self) -> Result<()> {
        ensure!(
            !self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .cancelled,
            Cancelled
        );
        Ok(())
    }

    fn attach(&self, reader: WgcRegionCancel) -> Result<Attached<'_>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!state.cancelled, Cancelled);
        ensure!(
            state.reader.is_none(),
            "Capture cancellation is already attached"
        );
        state.reader = Some(reader);
        Ok(Attached { cancellation: self })
    }
}

struct Attached<'a> {
    cancellation: &'a Cancellation,
}

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        self.cancellation
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reader
            .take();
    }
}

pub(super) fn with_region<T>(
    region: Region,
    cancellation: &Cancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    cancellation.check_active()?;
    let monitor = region.native_monitor()?;
    let size = region.source_size();
    let pixels = pixel_rect(size.0, size.1, region.bounds())?;
    let clock = NativeClock::performance_counter()?;
    cancellation.check_active()?;
    let mut source = monitor.wgc_region_reader(size, pixels)?;
    let _attached = cancellation.attach(source.cancel_handle())?;
    consume(&mut |demand| {
        cancellation.check_active()?;
        let sample = source.read_sample(demand == FrameDemand::New);
        cancellation.check_active()?;
        Ok(sample?.map(|frame| RegionFrame {
            pixels: frame.pixels.clone(),
            time: clock.windows_frame_time(frame.system_time_100ns, frame.observed_at),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_selection_never_opens_another_reader() {
        let signal = Cancellation::default();
        assert!(signal.check_active().is_ok());
        signal.cancel();
        signal.cancel();
        assert!(signal.check_active().unwrap_err().is::<Cancelled>());
    }
}
