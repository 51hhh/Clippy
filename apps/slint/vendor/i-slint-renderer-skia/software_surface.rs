// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

use i_slint_core::api::{PhysicalSize as PhysicalWindowSize, Window};
use i_slint_core::graphics::RequestedGraphicsAPI;
use i_slint_core::partial_renderer::DirtyRegion;
use i_slint_core::renderer::DrawOutcome;

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;

use crate::SkiaSharedContext;

#[cfg(feature = "softbuffer")]
fn clamp_damage_rect(
    logical: i_slint_core::lengths::LogicalRect,
    scale_factor: i_slint_core::lengths::ScaleFactor,
    buffer_width: u32,
    buffer_height: u32,
) -> Option<softbuffer::Rect> {
    let physical_rect = (logical * scale_factor).round_out();
    let max_w = i64::from(buffer_width);
    let max_h = i64::from(buffer_height);
    let x0 = (physical_rect.min_x().floor() as i64).clamp(0, max_w);
    let y0 = (physical_rect.min_y().floor() as i64).clamp(0, max_h);
    let x1 = (physical_rect.max_x().ceil() as i64).clamp(0, max_w);
    let y1 = (physical_rect.max_y().ceil() as i64).clamp(0, max_h);
    let width = NonZeroU32::new(u32::try_from(x1 - x0).unwrap_or(0))?;
    let height = NonZeroU32::new(u32::try_from(y1 - y0).unwrap_or(0))?;
    Some(softbuffer::Rect { x: x0 as u32, y: y0 as u32, width, height })
}

pub trait RenderBuffer {
    fn with_buffer(
        &self,
        window: &Window,
        size: PhysicalWindowSize,
        render_callback: &mut dyn FnMut(
            NonZeroU32,
            NonZeroU32,
            skia_safe::ColorType,
            u8,
            &mut [u8],
        ) -> Result<
            Option<DirtyRegion>,
            i_slint_core::platform::PlatformError,
        >,
    ) -> Result<(), i_slint_core::platform::PlatformError>;
}

#[cfg(feature = "softbuffer")]
struct SoftbufferRenderBuffer {
    _context: softbuffer::Context<Arc<dyn raw_window_handle::HasDisplayHandle + Send + Sync>>,
    surface: RefCell<
        softbuffer::Surface<
            Arc<dyn raw_window_handle::HasDisplayHandle + Send + Sync>,
            Arc<dyn raw_window_handle::HasWindowHandle + Send + Sync>,
        >,
    >,
}

#[cfg(feature = "softbuffer")]
impl RenderBuffer for SoftbufferRenderBuffer {
    fn with_buffer(
        &self,
        window: &Window,
        size: PhysicalWindowSize,
        render_callback: &mut dyn FnMut(
            NonZeroU32,
            NonZeroU32,
            skia_safe::ColorType,
            u8,
            &mut [u8],
        ) -> Result<
            Option<DirtyRegion>,
            i_slint_core::platform::PlatformError,
        >,
    ) -> Result<(), i_slint_core::platform::PlatformError> {
        let Some((width, height)) = size.width.try_into().ok().zip(size.height.try_into().ok())
        else {
            // Nothing to render
            return Ok(());
        };

        let mut surface = self.surface.borrow_mut();

        surface
            .resize(width, height)
            .map_err(|e| format!("Error resizing softbuffer surface: {e}"))?;

        let mut target_buffer = surface
            .buffer_mut()
            .map_err(|e| format!("Error retrieving softbuffer rendering buffer: {e}"))?;

        let age = target_buffer.age();
        let dirty_region = render_callback(
            width,
            height,
            skia_safe::ColorType::BGRA8888,
            age,
            bytemuck::cast_slice_mut(target_buffer.as_mut()),
        )?;

        if age > 0 {
            if let Some(dirty_region) = dirty_region {
                let scale_factor = i_slint_core::lengths::ScaleFactor::new(window.scale_factor());
                let mut has_dirty = false;
                let damage_rects: Vec<_> = dirty_region
                    .iter()
                    .filter_map(|logical| {
                        has_dirty = true;
                        clamp_damage_rect(logical.to_rect(), scale_factor, width.get(), height.get())
                    })
                    .collect();
                if !has_dirty || !damage_rects.is_empty() {
                    target_buffer.present_with_damage(&damage_rects)
                } else {
                    target_buffer.present()
                }
            } else {
                target_buffer.present()
            }
        } else {
            target_buffer.present()
        }
        .map_err(|e| format!("Error presenting softbuffer buffer after skia rendering: {e}"))?;

        Ok(())
    }
}

/// This surface renders into the given window using Skia's software rasterize.
pub struct SoftwareSurface {
    render_buffer: Box<dyn RenderBuffer>,
    transparent: Cell<bool>,
}

impl super::Surface for SoftwareSurface {
    #[cfg(feature = "softbuffer")]
    fn new(
        _shared_context: &SkiaSharedContext,
        window_handle: Arc<dyn raw_window_handle::HasWindowHandle + Send + Sync>,
        display_handle: Arc<dyn raw_window_handle::HasDisplayHandle + Send + Sync>,
        _size: PhysicalWindowSize,
        _requested_graphics_api: Option<RequestedGraphicsAPI>,
        transparent: bool,
    ) -> Result<Self, i_slint_core::platform::PlatformError> {
        let _context = softbuffer::Context::new(display_handle)
            .map_err(|e| format!("Error creating softbuffer context: {e}"))?;

        let surface =
            softbuffer::Surface::new(&_context, window_handle).map_err(|softbuffer_error| {
                format!("Error creating softbuffer surface: {softbuffer_error}")
            })?;

        let surface_access =
            Box::new(SoftbufferRenderBuffer { _context, surface: RefCell::new(surface) });

        Ok(Self { render_buffer: surface_access, transparent: Cell::new(transparent) })
    }

    #[cfg(not(feature = "softbuffer"))]
    fn new(
        _shared_context: &SkiaSharedContext,
        _window_handle: Arc<dyn raw_window_handle::HasWindowHandle + Send + Sync>,
        _display_handle: Arc<dyn raw_window_handle::HasDisplayHandle + Send + Sync>,
        _size: PhysicalWindowSize,
        _requested_graphics_api: Option<RequestedGraphicsAPI>,
        transparent: bool,
    ) -> Result<Self, i_slint_core::platform::PlatformError> {
        struct DummyBuffer;
        impl RenderBuffer for DummyBuffer {
            fn with_buffer(
                &self,
                _window: &Window,
                _size: PhysicalWindowSize,
                _render_callback: &mut dyn FnMut(
                    std::num::NonZeroU32,
                    std::num::NonZeroU32,
                    skia_safe::ColorType,
                    u8,
                    &mut [u8],
                ) -> Result<
                    Option<DirtyRegion>,
                    i_slint_core::platform::PlatformError,
                >,
            ) -> Result<(), i_slint_core::platform::PlatformError> {
                Err("Slint's Skia renderer compiled without the 'softbuffer' feature cannot render into a window".into())
            }
        }
        let mut surface: Self = DummyBuffer.into();
        surface.transparent.set(transparent);
        Ok(surface)
    }

    fn name(&self) -> &'static str {
        "software"
    }

    fn resize_event(
        &self,
        _size: PhysicalWindowSize,
    ) -> Result<(), i_slint_core::platform::PlatformError> {
        Ok(())
    }

    fn render(
        &self,
        window: &Window,
        size: PhysicalWindowSize,
        callback: &dyn Fn(
            &skia_safe::Canvas,
            Option<&mut skia_safe::gpu::DirectContext>,
            u8,
        )
            -> Result<Option<DirtyRegion>, i_slint_core::platform::PlatformError>,
        pre_present_callback: &RefCell<Option<Box<dyn FnMut()>>>,
    ) -> Result<DrawOutcome, i_slint_core::platform::PlatformError> {
        self.render_buffer.with_buffer(
            window,
            size,
            &mut |width, height, pixel_format, age, pixels| {
                // Keep premultiplied BGRA alpha so transparent windows and drop shadows composite cleanly on Wayland/X11.
                let image_info = crate::image_info(
                    (width.get() as i32, height.get() as i32),
                    pixel_format,
                    skia_safe::AlphaType::Premul,
                );
                // A scanout buffer may carry padding at the end of each row:
                // DRM dumb buffers have their pitch aligned by the driver, so a
                // 1366 px wide XRGB8888 row occupies 5504 bytes, not 5464.
                // Take the row length from the buffer, as the display does.
                let row_bytes = pixels.len() / height.get() as usize;
                let row_bytes = (row_bytes >= image_info.min_row_bytes()).then_some(row_bytes);
                let mut surface_borrow =
                    skia_safe::surfaces::wrap_pixels(&image_info, pixels, row_bytes, None)
                        .ok_or_else(|| {
                            "Error wrapping target buffer for rendering into with Skia".to_string()
                        })?;

                let dirty_region = callback(surface_borrow.canvas(), None, age)?;

                if let Some(pre_present_callback) = pre_present_callback.borrow_mut().as_mut() {
                    pre_present_callback();
                }

                Ok(dirty_region)
            },
        )?;
        Ok(DrawOutcome::Success)
    }

    fn bits_per_pixel(&self) -> Result<u8, i_slint_core::platform::PlatformError> {
        Ok(if self.transparent.get() { 32 } else { 24 })
    }

    fn presentation_may_use_transparency(&self) -> bool {
        self.transparent.get()
    }

    fn set_transparent(&self, transparent: bool) -> Result<(), i_slint_core::platform::PlatformError> {
        self.transparent.set(transparent);
        Ok(())
    }

    fn use_partial_rendering(&self) -> bool {
        true
    }
}

impl<T: RenderBuffer + 'static> From<T> for SoftwareSurface {
    fn from(render_buffer: T) -> Self {
        Self { render_buffer: Box::new(render_buffer), transparent: Cell::new(false) }
    }
}

impl<T: RenderBuffer + 'static> RenderBuffer for Rc<T> {
    fn with_buffer(
        &self,
        window: &Window,
        size: PhysicalWindowSize,
        render_callback: &mut dyn FnMut(
            NonZeroU32,
            NonZeroU32,
            skia_safe::ColorType,
            u8,
            &mut [u8],
        ) -> Result<
            Option<DirtyRegion>,
            i_slint_core::platform::PlatformError,
        >,
    ) -> Result<(), i_slint_core::platform::PlatformError> {
        self.as_ref().with_buffer(window, size, render_callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_core::lengths::{LogicalPoint, LogicalRect, LogicalSize, ScaleFactor};

    #[cfg(feature = "softbuffer")]
    #[test]
    fn clamp_damage_rect_stays_within_fractional_buffer_bounds() {
        let scale = ScaleFactor::new(1.3333334);
        let rect = clamp_damage_rect(
            LogicalRect::new(LogicalPoint::new(-4.0, 2.0), LogicalSize::new(380.0, 400.0)),
            scale,
            500,
            530,
        )
        .expect("overlapping damage rect should produce a clamped region");
        assert_eq!(rect.x, 0);
        assert_eq!(rect.y, 2);
        assert!(rect.x + rect.width.get() <= 500);
        assert!(rect.y + rect.height.get() <= 530);

        assert!(
            clamp_damage_rect(
                LogicalRect::new(LogicalPoint::new(400.0, 0.0), LogicalSize::new(20.0, 20.0)),
                scale,
                500,
                530,
            )
            .is_none()
        );
    }
}
