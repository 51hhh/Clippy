use super::{
    gnome, pixel_rect, screencast,
    screencast_stream::{ScreenCastStream, StreamMode},
    validate_outputs,
    wayland_outputs::Registry,
    Backend, DesktopRect, FrozenCapture, FrozenOutput, FrozenPixels, Origin, Reader,
    RegionCancellation, RegionFrame,
};
use anyhow::{bail, ensure, Context, Result};
use image::metadata::Orientation;
use libwayshot_xcap::{output::OutputInfo, WayshotConnection};
use std::{sync::mpsc, time::Instant};
use wayland_client::protocol::wl_output::Transform;

pub(super) fn freeze() -> Result<Vec<FrozenOutput>> {
    let mutter = super::linux::backend_hint() == Some(Backend::Mutter);
    let connection = if mutter {
        WayshotConnection::new().context("Cannot read Wayland outputs")?
    } else {
        let registry = Registry::connect()?;
        ensure!(
            supports_direct_capture(&registry),
            "This Wayland desktop requires choosing a screen for capture"
        );
        WayshotConnection::from_connection(registry.connection)
            .context("Cannot read Wayland outputs")?
    };
    freeze_outputs(&connection, mutter)
}

fn supports_direct_capture(registry: &Registry) -> bool {
    registry.has("zwlr_screencopy_manager_v1", 3) && registry.has("zxdg_output_manager_v1", 3)
}

pub(super) fn probe_backend() -> Result<Backend> {
    let registry = Registry::connect()?;
    Ok(if supports_direct_capture(&registry) {
        Backend::Wlroots
    } else {
        Backend::ScreenCastPortal
    })
}

fn freeze_outputs(connection: &WayshotConnection, mutter: bool) -> Result<Vec<FrozenOutput>> {
    let outputs = connection.get_all_outputs();
    let areas = outputs
        .iter()
        .map(|output| (output.name.clone(), logical_geometry(output)))
        .collect::<Vec<_>>();
    let gnome = if mutter {
        Some(gnome::capture_areas(&areas))
    } else {
        None
    };
    let mut frames = match gnome {
        Some(Ok(frames)) => Some(frames.into_iter()),
        Some(Err(error)) => return Err(error.context("Mutter did not deliver a frozen frame")),
        None => None,
    };
    areas
        .into_iter()
        .zip(outputs)
        .map(|((name, geometry), output)| {
            let pixels = match frames.as_mut() {
                Some(frames) => frames.next().expect("RecordArea preserves output order")?,
                None => native_frame(connection, output)?,
            };
            if pixels.width < geometry.width || pixels.height < geometry.height {
                bail!("Captured output {name} is smaller than its logical viewport");
            }
            let origin = if frames.is_some() {
                Origin::Mutter
            } else {
                Origin::Wayland
            };
            Ok(FrozenOutput::new(name, geometry, pixels, origin))
        })
        .collect()
}

pub(super) fn freeze_selection(
    cancellation: &RegionCancellation,
    publish: impl FnOnce(Result<FrozenCapture>),
) {
    let result = prepare_selection(cancellation).and_then(|selection| {
        cancellation.check_active()?;
        Ok(selection)
    });
    let (mut frozen, portal) = match result {
        Ok(selection) => selection,
        Err(error) => return publish(Err(error)),
    };
    if let Some(portal) = portal {
        let (claim, requested) = mpsc::sync_channel(1);
        frozen.outputs[0].output.handoff = Some(PortalHandoff {
            claim,
            fresh_from: None,
            transform: portal.transform,
        });
        publish(Ok(frozen));
        // 回调只交付图片和一次性句柄，D-Bus 与 PipeWire 的关闭不会阻塞界面。
        if let Ok(receiver) = requested.recv() {
            let _ = receiver.send(portal);
        }
    } else {
        publish(Ok(frozen));
    }
}

fn prepare_selection(
    cancellation: &RegionCancellation,
) -> Result<(FrozenCapture, Option<PortalCapture>)> {
    if super::linux::backend_hint() == Some(Backend::Mutter) {
        let outputs = freeze()?;
        validate_outputs(&outputs)?;
        return Ok((FrozenCapture::direct(outputs), None));
    }

    let registry = Registry::connect()?;
    if supports_direct_capture(&registry) {
        let connection = WayshotConnection::from_connection(registry.connection)
            .context("Cannot read Wayland outputs")?;
        let outputs = freeze_outputs(&connection, false)?;
        validate_outputs(&outputs)?;
        return Ok((FrozenCapture::direct(outputs), None));
    }
    drop(registry);

    let mut portal = screencast::ScreenCast::connect(cancellation)?
        .context("This Wayland desktop has no monitor capture provider")?;
    let granted = portal.authorize(cancellation)?;
    let authorized_at = super::screencast_stream::monotonic_ns()?;
    let outputs = Registry::connect()?.displays()?;
    let index = screencast::monitor_index(&granted, outputs.iter().map(|output| output.geometry))?;
    let output = &outputs[index];
    let geometry = output.geometry;
    let name = output.name.clone();
    let kde = crate::session::is_kde();
    let size = output
        .portal_pixel_size(kde)
        .context("ScreenCast capture on a rotated display is unavailable")?;
    ensure!(
        size.0 >= geometry.width && size.1 >= geometry.height,
        "ScreenCast output is smaller than its logical viewport"
    );
    let output_count = outputs.len();
    if kde {
        portal.wait_for_kwin_close_effects(cancellation)?;
    }
    let node = granted.pipe_wire_node_id();
    let (stream, pixels) =
        portal.open_stream(node, size, StreamMode::Freeze(authorized_at), cancellation)?;
    let outputs = vec![FrozenOutput::new(name, geometry, pixels, Origin::Wayland)];
    validate_outputs(&outputs)?;
    Ok((
        FrozenCapture {
            outputs,
            output_count,
        },
        Some(PortalCapture {
            stream,
            portal,
            node,
            transform: output.transform,
        }),
    ))
}

struct PortalCapture {
    stream: ScreenCastStream,
    portal: screencast::ScreenCast,
    node: u32,
    transform: Transform,
}

pub(super) struct PortalHandoff {
    claim: mpsc::SyncSender<mpsc::SyncSender<PortalCapture>>,
    fresh_from: Option<i64>,
    transform: Transform,
}

impl PortalHandoff {
    pub fn overlay_closed(&mut self, closed: std::time::Instant) -> Result<()> {
        self.fresh_from = Some(super::screencast_stream::monotonic_ns_at(closed)?);
        Ok(())
    }

    pub fn with_region<T>(
        self,
        name: &str,
        geometry: DesktopRect,
        source_size: (u32, u32),
        bounds: [f32; 4],
        cancellation: &RegionCancellation,
        consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
    ) -> Result<T> {
        cancellation.check_active()?;
        let pixels = pixel_rect(source_size.0, source_size.1, bounds)?;
        let outputs = Registry::connect()?.displays()?;
        let current = outputs
            .iter()
            .find(|output| output.name == name)
            .context("Capture output is unavailable")?;
        ensure!(
            current.geometry == geometry
                && current.transform == self.transform
                && current.desktop_pixel_size() == source_size,
            "Capture output changed display mode"
        );
        let (reply, authorized) = mpsc::sync_channel(1);
        self.claim
            .send(reply)
            .context("The shared screen is no longer available")?;
        let PortalCapture {
            portal,
            mut stream,
            node,
            ..
        } = authorized.recv()?;
        if crate::session::is_kde() {
            let closed_at = self.fresh_from.context("Capture overlay is still open")?;
            portal.wait_for_kwin_close_effects(cancellation)?;
            // 静止屏幕在关闭特效之后可能不再提交画面。重接原节点向 KWin 请求当前帧。
            drop(stream);
            (stream, _) = portal.open_stream(
                node,
                source_size,
                StreamMode::RegionAfter(pixels, closed_at),
                cancellation,
            )?;
        } else {
            portal.resume_region(&stream, pixels, self.fresh_from, cancellation)?;
        }
        consume(&mut |demand| stream.read_region(demand))
    }
}

fn native_frame(connection: &WayshotConnection, output: &OutputInfo) -> Result<FrozenPixels> {
    let mut image = connection
        .screenshot_single_output(output, false)
        .context("This Wayland compositor did not provide output capture")?;
    image.apply_orientation(capture_orientation(output.transform)?);
    Ok(image.into_rgba8().into())
}

fn capture_orientation(transform: Transform) -> Result<Orientation> {
    // 单屏 screencopy 交付的是原始扫描方向，选区使用桌面展示方向。
    Ok(match transform {
        Transform::Normal => Orientation::NoTransforms,
        Transform::_90 => Orientation::Rotate90,
        Transform::_180 => Orientation::Rotate180,
        Transform::_270 => Orientation::Rotate270,
        Transform::Flipped => Orientation::FlipHorizontal,
        Transform::Flipped90 => Orientation::Rotate90FlipH,
        Transform::Flipped180 => Orientation::FlipVertical,
        Transform::Flipped270 => Orientation::Rotate270FlipH,
        _ => bail!("Unsupported Wayland output transform: {transform:?}"),
    })
}

fn logical_geometry(output: &OutputInfo) -> DesktopRect {
    let logical = output.logical_region.inner;
    DesktopRect {
        x: logical.position.x,
        y: logical.position.y,
        width: logical.size.width,
        height: logical.size.height,
    }
}

fn selected_output<'a>(
    connection: &'a WayshotConnection,
    name: &str,
    expected: DesktopRect,
) -> Result<&'a OutputInfo> {
    let output = connection
        .get_all_outputs()
        .iter()
        .find(|output| output.name == name)
        .context("Capture output is unavailable")?;
    ensure!(
        logical_geometry(output) == expected,
        "Capture output changed geometry"
    );
    Ok(output)
}

pub(super) fn verify_output(name: &str, geometry: DesktopRect) -> Result<()> {
    let connection = WayshotConnection::new().context("Cannot read Wayland outputs")?;
    selected_output(&connection, name, geometry).map(|_| ())
}

pub(super) fn with_region<T>(
    name: &str,
    geometry: DesktopRect,
    source_size: (u32, u32),
    bounds: [f32; 4],
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    let pixels = pixel_rect(source_size.0, source_size.1, bounds)?;
    let registry = Registry::connect()?;
    let direct = supports_direct_capture(&registry);
    let outputs = registry.displays()?;
    let output = outputs
        .iter()
        .find(|output| output.name == name && output.geometry == geometry)
        .context("Capture output changed geometry")?;
    let kde = crate::session::is_kde();
    if let Some(portal_size) = output.portal_pixel_size(kde) {
        if let Some(mut portal) = screencast::ScreenCast::connect(cancellation)? {
            let stream = portal.authorize(cancellation)?;
            let authorized_at = kde
                .then(super::screencast_stream::monotonic_ns)
                .transpose()?;
            let current = Registry::connect()?.displays()?;
            let index =
                screencast::monitor_index(&stream, current.iter().map(|output| output.geometry))?;
            let live = &current[index];
            ensure!(
                live.name == name,
                "Share the same display that was used for the screenshot"
            );
            ensure!(
                live.geometry == geometry
                    && live.transform == output.transform
                    && live.size == output.size
                    && portal_size == source_size,
                "Capture output changed display mode"
            );
            let mode = if let Some(authorized_at) = authorized_at {
                portal.wait_for_kwin_close_effects(cancellation)?;
                StreamMode::RegionAfter(pixels, authorized_at)
            } else {
                StreamMode::Region(pixels)
            };
            let (mut stream, _) =
                portal.open_stream(stream.pipe_wire_node_id(), source_size, mode, cancellation)?;
            return consume(&mut |demand| stream.read_region(demand));
        }
    }
    cancellation.check_active()?;
    ensure!(direct, "This desktop requires a screen sharing session");
    let connection = WayshotConnection::new().context("Cannot read Wayland outputs")?;
    let output = selected_output(&connection, name, geometry)?;
    consume(&mut |_| {
        cancellation.check_active()?;
        let frame = native_frame(&connection, output)?;
        let observed = Instant::now();
        ensure!(
            (frame.width, frame.height) == source_size,
            "Capture output changed size"
        );
        let [left, top, right, bottom] = bounds;
        let pixels = frame.crop(left, top, right, bottom)?;
        Ok(Some(RegionFrame::observed(pixels, observed)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn screencopy_pixels_follow_output_orientation() {
        let raw = DynamicImage::ImageRgba8(RgbaImage::from_fn(3, 2, |x, y| {
            Rgba([(y * 3 + x + 1) as u8, 0, 0, 255])
        }));
        let cases = [
            (Transform::Normal, (3, 2), [1, 2, 3, 4, 5, 6]),
            (Transform::_90, (2, 3), [4, 1, 5, 2, 6, 3]),
            (Transform::_180, (3, 2), [6, 5, 4, 3, 2, 1]),
            (Transform::_270, (2, 3), [3, 6, 2, 5, 1, 4]),
            (Transform::Flipped, (3, 2), [3, 2, 1, 6, 5, 4]),
            (Transform::Flipped90, (2, 3), [1, 4, 2, 5, 3, 6]),
            (Transform::Flipped180, (3, 2), [4, 5, 6, 1, 2, 3]),
            (Transform::Flipped270, (2, 3), [6, 3, 5, 2, 4, 1]),
        ];

        for (transform, dimensions, expected) in cases {
            let mut frame = raw.clone();
            frame.apply_orientation(capture_orientation(transform).unwrap());
            let frame = frame.into_rgba8();
            assert_eq!(frame.dimensions(), dimensions, "{transform:?}");
            let actual = frame.pixels().map(|pixel| pixel[0]).collect::<Vec<_>>();
            assert_eq!(actual, expected, "{transform:?}");
        }
    }
}
