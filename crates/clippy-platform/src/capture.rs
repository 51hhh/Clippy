use anyhow::{ensure, Result};
use clippy_core::clipboard::validate_image_layout;
use image::RgbaImage;
use std::{
    sync::{
        mpsc::{self, SyncSender},
        Arc,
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
#[cfg(target_os = "linux")]
pub mod wayland_scroll;
pub mod window_pick;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub use portal::system_screenshot;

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
    pub name: String,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub display_id: u32,
    pub geometry: DesktopRect,
    pub pixels: FrozenPixels,
}

pub struct FrozenCapture {
    pub outputs: Vec<FrozenOutput>,
    pub output_count: usize,
    pub source: CaptureSource,
}

impl FrozenCapture {
    fn direct(outputs: Vec<FrozenOutput>) -> Self {
        Self {
            output_count: outputs.len(),
            outputs,
            source: CaptureSource::default(),
        }
    }
}

#[derive(Default)]
pub struct CaptureSource {
    #[cfg(target_os = "linux")]
    portal: Option<wayland::PortalHandoff>,
    #[cfg(target_os = "macos")]
    excluded_control: Option<MacControlWindow>,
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

impl CaptureSource {
    pub fn uses_portal(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.portal.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    pub fn overlay_closed(&mut self, _closed: std::time::Instant) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(handoff) = &mut self.portal {
            handoff.overlay_closed(_closed)?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn exclude_recording_control(&mut self, control: MacControlWindow) {
        self.excluded_control = Some(control);
    }
}

pub struct Region {
    pub output: String,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub display_id: u32,
    pub geometry: DesktopRect,
    pub source_size: (u32, u32),
    pub bounds: [f32; 4],
    pub source: CaptureSource,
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
    #[cfg(target_os = "linux")]
    signal: tokio::sync::watch::Sender<bool>,
    #[cfg(target_os = "macos")]
    signal: Arc<std::sync::atomic::AtomicBool>,
}

impl RegionCancellation {
    pub fn cancel(&self) {
        #[cfg(target_os = "linux")]
        self.signal.send_replace(true);
        #[cfg(target_os = "macos")]
        self.signal
            .store(true, std::sync::atomic::Ordering::Release);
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

    #[cfg(target_os = "linux")]
    fn check_active(&self) -> Result<()> {
        ensure!(!*self.signal.borrow(), ScreenSharingCancelled);
        Ok(())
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

struct ReadRequest {
    demand: FrameDemand,
    reply: SyncSender<Result<Option<RegionFrame>>>,
}
pub struct RegionReader {
    commands: Option<SyncSender<ReadRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl RegionReader {
    pub fn open(region: Region, cancellation: RegionCancellation) -> Result<Self> {
        let (commands, requests) = mpsc::sync_channel::<ReadRequest>(1);
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("clippy-region-source".into())
            .spawn(move || {
                let mut ready = Some(ready);
                let result = with_region_reader(region, &cancellation, |read| {
                    ready.take().expect("采集源只打开一次").send(Ok(()))?;
                    while let Ok(request) = requests.recv() {
                        if request.reply.send(read(request.demand)).is_err() {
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
            commands: Some(commands),
            thread: Some(thread),
        })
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
        let (reply, image) = mpsc::sync_channel(1);
        self.commands
            .as_ref()
            .expect("采集源处于读状态")
            .send(ReadRequest { demand, reply })?;
        image.recv()?
    }
}

impl Drop for RegionReader {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn with_region_reader<T>(
    region: Region,
    _cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    let Region {
        #[cfg(target_os = "linux")]
        output,
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        display_id,
        geometry,
        source_size,
        bounds: [left, top, right, bottom],
        source: _source,
        ..
    } = region;
    #[cfg(target_os = "linux")]
    if let Some(handoff) = _source.portal {
        return handoff.with_region(
            &output,
            geometry,
            source_size,
            [left, top, right, bottom],
            _cancellation,
            consume,
        );
    }
    #[cfg(target_os = "linux")]
    if crate::session::is_wayland() {
        if crate::session::is_gnome() {
            let (area, crop, expected_size) =
                gnome_region(geometry, source_size, [left, top, right, bottom])?;
            return gnome::with_area(output, area, |read| {
                consume(&mut |demand| {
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
            });
        }
        return wayland::with_region(
            &output,
            geometry,
            source_size,
            [left, top, right, bottom],
            _cancellation,
            consume,
        );
    }
    #[cfg(target_os = "linux")]
    {
        let rectangle = x11_region_rect(geometry, [left, top, right, bottom])?;
        let source = x11::Source::open()?;
        consume(&mut |_| {
            let pixels = source.read(rectangle)?;
            Ok(Some(RegionFrame::observed(pixels, Instant::now())))
        })
    }
    #[cfg(target_os = "windows")]
    {
        let monitor = resolve_native_monitor(display_id, geometry)?;
        let pixels = pixel_rect(source_size.0, source_size.1, [left, top, right, bottom])?;
        let clock = clock::NativeClock::performance_counter()?;
        let mut source = monitor.wgc_region_reader(source_size, pixels)?;
        consume(&mut |demand| {
            Ok(source
                .read_sample(demand == FrameDemand::New)?
                .map(|frame| RegionFrame {
                    pixels: frame.pixels.clone(),
                    time: clock.windows_frame_time(frame.system_time_100ns, frame.observed_at),
                }))
        })
    }
    #[cfg(target_os = "macos")]
    {
        _cancellation.check_recording_start()?;
        let monitor = resolve_native_monitor(display_id, geometry)?;
        let bounds = [left, top, right, bottom];
        if macos::stream_supported() {
            let mut source = macos::ScreenStream::open(
                display_id,
                source_size,
                bounds,
                _source.excluded_control,
                _cancellation,
            )?;
            return consume(&mut |demand| source.read(demand));
        }
        ensure!(
            _source.excluded_control.is_none(),
            "Recording control exclusion requires ScreenCaptureKit"
        );
        consume(&mut |_| {
            let image = monitor.capture_image()?;
            let time = Instant::now();
            ensure!(
                image.dimensions() == source_size,
                "Capture output changed size"
            );
            let pixels = crop_rgba(image.as_raw(), source_size.0, source_size.1, bounds)?;
            Ok(Some(RegionFrame::observed(pixels, time)))
        })
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn resolve_native_monitor(id: u32, geometry: DesktopRect) -> Result<xcap::Monitor> {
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
    let outputs = if crate::session::is_wayland() {
        wayland::freeze()?
    } else {
        x11::freeze()?
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let outputs = native_freeze()?;
    validate_outputs(&outputs)?;
    Ok(outputs)
}

// 回调交付冻结图后，后台线程继续持有可移交的 Portal 会话，直到选区确认或放弃。
pub fn freeze_selection(
    _cancellation: &RegionCancellation,
    publish: impl FnOnce(Result<FrozenCapture>),
) {
    #[cfg(target_os = "linux")]
    if crate::session::is_wayland() {
        return wayland::freeze_selection(_cancellation, publish);
    }
    publish(freeze().map(FrozenCapture::direct));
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
            Ok(FrozenOutput {
                name: monitor.name()?,
                display_id: monitor.id()?,
                geometry: DesktopRect {
                    x: monitor.x()?,
                    y: monitor.y()?,
                    width,
                    height,
                },
                pixels: image.into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn native_resume_selects_the_original_id_with_two_displays_of_the_same_model() {
        let displays = [(11, "Display #42"), (12, "Display #42")];
        assert_eq!(
            super::select_native_display(displays, 12, |display| Some(display.0)).unwrap(),
            (12, "Display #42")
        );
        assert!(
            super::select_native_display([displays[0]], 12, |display| Some(display.0)).is_err()
        );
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
