use super::{
    x11_region_rect, DesktopRect, FrozenOutput, Origin, Reader, Region, RegionCancellation,
    RegionFrame,
};
use anyhow::{ensure, Context, Result};
use std::time::Instant;
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::{
        randr::{ConnectionExt as _, MonitorInfo, Output},
        xproto::{Atom, ConnectionExt as _, Window},
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Monitor {
    root: Window,
    name: Atom,
    outputs: Vec<Output>,
    geometry: DesktopRect,
}

impl Monitor {
    fn from_info(root: Window, monitor: MonitorInfo) -> Self {
        let mut outputs = monitor.outputs;
        outputs.sort_unstable();
        Self {
            root,
            name: monitor.name,
            outputs,
            geometry: DesktopRect {
                x: i32::from(monitor.x),
                y: i32::from(monitor.y),
                width: u32::from(monitor.width),
                height: u32::from(monitor.height),
            },
        }
    }

    fn list(connection: &RustConnection, root: Window) -> Result<Vec<Self>> {
        Ok(connection
            .randr_get_monitors(root, true)?
            .reply()?
            .monitors
            .into_iter()
            .map(|info| Self::from_info(root, info))
            .collect())
    }

    pub(crate) fn verify(&self, connection: &RustConnection, root: Window) -> Result<()> {
        ensure!(self.root == root, "Capture output changed X11 screen");
        self.verify_current(&Self::list(connection, root)?)
    }

    fn verify_current(&self, monitors: &[Self]) -> Result<()> {
        ensure!(
            monitors.contains(self),
            "Capture output changed X11 monitor layout"
        );
        Ok(())
    }
}

struct Source {
    connection: RustConnection,
    root: Window,
    layout: PixelLayout,
}

impl Source {
    fn open() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = &connection.setup().roots[screen];
        let visual = root
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.visual_id == root.root_visual)
            .context("Missing X11 root visual")?;
        let layout = PixelLayout::from_visual_type(*visual)?;
        let root = root.root;
        Ok(Self {
            connection,
            root,
            layout,
        })
    }

    fn read(&self, geometry: DesktopRect) -> Result<image::RgbaImage> {
        let width = u16::try_from(geometry.width)?;
        let height = u16::try_from(geometry.height)?;
        let bytes = usize::from(width) * usize::from(height) * 4;
        clippy_core::clipboard::validate_image_layout(
            usize::from(width),
            usize::from(height),
            bytes,
        )
        .map_err(anyhow::Error::msg)?;
        let (image, _) = Image::get(
            &self.connection,
            self.root,
            geometry.x.try_into()?,
            geometry.y.try_into()?,
            width,
            height,
        )?;
        let mut rgba = Vec::with_capacity(bytes);
        for y in 0..height {
            for x in 0..width {
                let (red, green, blue) = self.layout.decode(image.get_pixel(x, y));
                rgba.extend_from_slice(&[
                    (red >> 8) as u8,
                    (green >> 8) as u8,
                    (blue >> 8) as u8,
                    255,
                ]);
            }
        }
        Ok(
            image::RgbaImage::from_raw(geometry.width, geometry.height, rgba)
                .expect("按行输出 RGBA 像素"),
        )
    }
}

pub(super) fn with_region<T>(
    region: &Region,
    monitor: &Monitor,
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    let rectangle = x11_region_rect(region.geometry(), region.bounds())?;
    let source = Source::open()?;
    monitor.verify(&source.connection, source.root)?;
    let mut valid = true;
    consume(&mut |_| {
        cancellation.check_active()?;
        ensure!(valid, "Capture output changed X11 monitor layout");
        let mut verify = || {
            monitor
                .verify(&source.connection, source.root)
                .inspect_err(|_| valid = false)
        };
        verify()?;
        let pixels = source.read(rectangle);
        let observed = Instant::now();
        // 复制期间也可能重排显示器，返回画面前再核对来源。
        verify()?;
        Ok(Some(RegionFrame::observed(pixels?, observed)))
    })
}

pub(super) fn freeze() -> Result<Vec<FrozenOutput>> {
    let source = Source::open()?;
    let connection = &source.connection;
    Monitor::list(connection, source.root)?
        .into_iter()
        .map(|monitor| {
            let geometry = monitor.geometry;
            ensure!(
                geometry.width > 0 && geometry.height > 0,
                "Empty X11 monitor"
            );
            let name =
                String::from_utf8_lossy(&connection.get_atom_name(monitor.name)?.reply()?.name)
                    .into_owned();
            let pixels = source.read(geometry)?;
            monitor.verify(connection, source.root)?;
            Ok(FrozenOutput::new(
                name,
                geometry,
                pixels.into(),
                Origin::X11(monitor),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: Atom, x: i16, outputs: &[Output]) -> Monitor {
        Monitor::from_info(
            1,
            MonitorInfo {
                name,
                x,
                width: 800,
                height: 600,
                outputs: outputs.to_vec(),
                ..Default::default()
            },
        )
    }

    #[test]
    fn frozen_x11_source_requires_identity_membership_and_geometry() {
        let selected = monitor(100, 800, &[40, 41]);
        let left = monitor(101, 0, &[42]);
        assert!(selected
            .verify_current(&[left, monitor(100, 800, &[41, 40])])
            .is_ok());
        assert!(selected
            .verify_current(&[monitor(101, 800, &[42]), monitor(100, 0, &[40, 41])])
            .is_err());
        assert!(selected
            .verify_current(&[monitor(100, 800, &[40, 42])])
            .is_err());
        assert!(selected
            .verify_current(&[monitor(101, 800, &[40, 41])])
            .is_err());
    }
}
