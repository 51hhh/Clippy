use super::{
    crop_rgba, gnome, gnome_region, wayland, x11, Backend, FrameDemand, FrozenOutput, Origin,
    Reader, Region, RegionCancellation, RegionFrame,
};
use crate::session::{self, DesktopSession};
use anyhow::{bail, ensure, Result};

pub(super) fn backend_hint() -> Option<Backend> {
    match session::current() {
        DesktopSession::X11 => Some(Backend::X11),
        DesktopSession::Wayland if session::is_gnome() => Some(Backend::Mutter),
        _ => None,
    }
}

pub(super) fn freeze() -> Result<Vec<FrozenOutput>> {
    match session::current() {
        DesktopSession::Wayland => wayland::freeze(),
        DesktopSession::X11 => x11::freeze(),
        _ => bail!("No Linux desktop session available"),
    }
}

pub(super) fn with_region<T>(
    mut region: Region,
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    if let Some(handoff) = region.output.handoff.take() {
        return handoff.with_region(
            region.output_name(),
            region.geometry(),
            region.source_size(),
            region.bounds(),
            cancellation,
            consume,
        );
    }
    match &region.output.origin {
        Origin::X11(monitor) => x11::with_region(&region, monitor, cancellation, consume),
        Origin::Mutter => with_mutter(region, cancellation, consume),
        Origin::Wayland => wayland::with_region(
            region.output_name(),
            region.geometry(),
            region.source_size(),
            region.bounds(),
            cancellation,
            consume,
        ),
    }
}

fn with_mutter<T>(
    region: Region,
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    wayland::verify_output(region.output_name(), region.geometry())?;
    cancellation.check_active()?;
    let (area, crop, expected_size) =
        gnome_region(region.geometry(), region.source_size(), region.bounds())?;
    gnome::with_area(region.output.name, area, |read| {
        consume(&mut |demand| {
            cancellation.check_active()?;
            let frame = read()?;
            if demand == FrameDemand::New && !frame.fresh {
                return Ok(None);
            }
            let pixels = frame.pixels;
            ensure!(
                (pixels.width, pixels.height) == expected_size,
                "Capture output changed size: expected {}x{}, received {}x{}",
                expected_size.0,
                expected_size.1,
                pixels.width,
                pixels.height
            );
            Ok(Some(RegionFrame {
                pixels: crop_rgba(&pixels.rgba, pixels.width, pixels.height, crop)?,
                time: frame.time,
            }))
        })
    })
}
