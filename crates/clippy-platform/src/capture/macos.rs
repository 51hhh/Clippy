use super::{
    clock::{ticks_to_ns, NativeClock},
    crop_rgba,
    latest::LatestFrames,
    macos_frame::{bgra_span, bgra_to_rgba, region_layout},
    FrameDemand, FrameTime, MacControlWindow, Reader, Region, RegionCancellation, RegionFrame,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use image::RgbaImage;
use libloading::Library;
use objc2::{
    define_class, extern_protocol, msg_send,
    rc::{autoreleasepool, Allocated, Retained},
    runtime::{AnyClass, AnyObject},
    AllocAnyThread, DefinedClass, MainThreadMarker,
};
use objc2_app_kit::NSView;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayIsActive, CGDisplayPixelsHigh, CGDisplayPixelsWide, CGDisplayRotation,
};
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{
    kCVPixelFormatType_32BGRA, CVPixelBufferGetHeight, CVPixelBufferGetIOSurface,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferIsPlanar,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSOperatingSystemVersion,
    NSProcessInfo, NSString,
};
use objc2_io_surface::{IOSurface, IOSurfaceLockOptions};
use std::{
    ffi::{c_void, CStr},
    num::NonZeroU32,
    ptr::{self, NonNull},
    slice,
    sync::{mpsc, Arc, OnceLock},
    time::{Duration, Instant},
};

pub(super) fn with_region<T>(
    region: Region,
    cancellation: &RegionCancellation,
    consume: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    cancellation.check_recording_start()?;
    let monitor = region.native_monitor()?;
    let size = region.source_size();
    let bounds = region.bounds();
    if stream_supported() {
        let mut source = ScreenStream::open(
            region.native_id(),
            size,
            bounds,
            &region.excluded_controls,
            cancellation,
        )?;
        return consume(&mut |demand| {
            cancellation.check_recording_start()?;
            source.read(demand)
        });
    }
    ensure!(
        region.excluded_controls.is_empty(),
        "Recording control exclusion requires ScreenCaptureKit"
    );
    consume(&mut |_| {
        cancellation.check_recording_start()?;
        let image = monitor.capture_image()?;
        let time = Instant::now();
        ensure!(image.dimensions() == size, "Capture output changed size");
        let pixels = crop_rgba(image.as_raw(), size.0, size.1, bounds)?;
        Ok(Some(RegionFrame::observed(pixels, time)))
    })
}

#[cfg(feature = "macos-recording-audio")]
pub mod audio;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const FRAME_WAIT: Duration = Duration::from_millis(16);
const SCREEN: isize = 0;
const COMPLETE: isize = 0;
const BLANK: isize = 2;
const SUSPENDED: isize = 3;
const STARTED: isize = 4;
const STOPPED: isize = 5;
const FRAMEWORK_PATH: &str =
    "/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit";

pub(super) fn stream_supported() -> bool {
    os_at_least(12, 3)
}

pub(crate) fn appkit_window_number(view: NonNull<c_void>) -> Result<NonZeroU32> {
    MainThreadMarker::new().context("AppKit window identity requires the main thread")?;
    // 调用方在取得原生句柄时仍借用窗口，NSView 在这里有效。
    let view = unsafe { view.cast::<NSView>().as_ref() };
    let window = view.window().context("AppKit view has no window")?;
    NonZeroU32::new(u32::try_from(window.windowNumber())?)
        .context("AppKit window has no window number")
}

fn os_at_least(major: isize, minor: isize) -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: minor,
        patchVersion: 0,
    })
}

fn framework() -> Result<&'static Library> {
    // 框架对象由 Objective-C 运行时登记，进程内保持加载才能保证类和常量有效。
    static FRAMEWORK: OnceLock<Result<Library, libloading::Error>> = OnceLock::new();
    FRAMEWORK
        .get_or_init(|| unsafe { Library::new(FRAMEWORK_PATH) })
        .as_ref()
        .map_err(|error| anyhow!("Loading ScreenCaptureKit: {error}"))
}

fn frame_key(name: &CStr) -> Result<&'static NSString> {
    let symbol = unsafe { framework()?.get::<*const *const NSString>(name.to_bytes_with_nul())? };
    unsafe { (*symbol).as_ref().and_then(|ptr| (*ptr).as_ref()) }
        .with_context(|| format!("Missing ScreenCaptureKit key {name:?}"))
}

fn class(name: &CStr) -> Result<&'static AnyClass> {
    AnyClass::get(name).with_context(|| format!("Missing ScreenCaptureKit class {name:?}"))
}

extern_protocol!(
    /// ScreenCaptureKit 的画面输出协议。
    ///
    /// # Safety
    /// 实现必须匹配 ScreenCaptureKit 的回调 ABI，样本的借用不能离开本次回调。
    #[allow(clippy::missing_safety_doc)]
    unsafe trait SCStreamOutput: NSObjectProtocol {
        /// # Safety
        /// 仅在系统提供的样本仍然有效时调用。
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output(&self, stream: &NSObject, sample: &CMSampleBuffer, kind: isize);
    }
);

extern_protocol!(
    /// ScreenCaptureKit 的流终止通知协议。
    ///
    /// # Safety
    /// 实现必须匹配 ScreenCaptureKit 的回调 ABI，错误对象的借用不能离开本次回调。
    #[allow(clippy::missing_safety_doc)]
    unsafe trait SCStreamDelegate: NSObjectProtocol {
        /// # Safety
        /// 仅在系统提供的错误对象仍然有效时调用。
        #[optional]
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn did_stop(&self, stream: &NSObject, error: &NSError);
    }
);

struct FrameOutputState {
    frames: Arc<LatestFrames<Arc<CapturedSurface>>>,
    size: (u32, u32),
    status_key: &'static NSString,
    display_time_key: Option<&'static NSString>,
    clock: NativeClock,
}

struct CapturedSurface {
    surface: SurfaceLease,
    time: FrameTime,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "ClippySlintScreenStreamOutput"]
    #[ivars = FrameOutputState]
    struct FrameOutput;

    unsafe impl SCStreamOutput for FrameOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output(&self, _stream: &NSObject, sample: &CMSampleBuffer, kind: isize) {
            if kind == SCREEN {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    autoreleasepool(|_| self.ivars().capture(sample));
                }));
            }
        }
    }

    unsafe impl SCStreamDelegate for FrameOutput {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn did_stop(&self, _stream: &NSObject, error: &NSError) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                autoreleasepool(|_| {
                    self.ivars()
                        .frames
                        .publish(Err(error.localizedDescription().to_string()))
                });
            }));
        }
    }
);

unsafe impl NSObjectProtocol for FrameOutput {}

impl FrameOutputState {
    fn capture(&self, sample: &CMSampleBuffer) {
        let observed = Instant::now();
        let Some(info) = sample_info(sample) else {
            return;
        };
        match frame_number(&info, self.status_key).map(|status| status.integerValue()) {
            Some(COMPLETE | STARTED) => {
                if let Some(buffer) = unsafe { sample.image_buffer() } {
                    let native_ns = self
                        .display_time_key
                        .and_then(|key| frame_number(&info, key))
                        .and_then(|time| display_time_ns(time.unsignedLongLongValue()));
                    let time = self.clock.timestamp(native_ns, observed);
                    let frame = SurfaceLease::new(&buffer, self.size)
                        .map(|surface| Some(Arc::new(CapturedSurface { surface, time })))
                        .map_err(|error| error.to_string());
                    self.frames.publish(frame);
                }
            }
            Some(BLANK | SUSPENDED) => self.frames.publish(Ok(None)),
            Some(STOPPED) => self
                .frames
                .publish(Err("ScreenCaptureKit stream stopped".into())),
            _ => {}
        }
    }
}

type FrameInfo = NSDictionary<NSString, AnyObject>;

fn sample_info(sample: &CMSampleBuffer) -> Option<Retained<FrameInfo>> {
    let attachments = unsafe { sample.sample_attachments_array(false)? };
    // CoreMedia 的附件是可桥接的 CFArray/CFDictionary。
    let array: &NSArray<FrameInfo> = unsafe { &*ptr::from_ref(&*attachments).cast() };
    array.firstObject()
}

fn frame_number(info: &FrameInfo, key: &NSString) -> Option<Retained<NSNumber>> {
    info.objectForKey(key)?.downcast().ok()
}

fn display_time_ns(mach_ticks: u64) -> Option<u64> {
    host_time_ns(unsafe { CMClock::make_host_time_from_system_units(mach_ticks) })
}

fn correlate_host_clock() -> Result<NativeClock> {
    let host_clock = unsafe { CMClock::host_time_clock() };
    NativeClock::correlate(|| {
        host_time_ns(unsafe { host_clock.time() }).context("Invalid Core Media host clock")
    })
}

fn host_time_ns(time: CMTime) -> Option<u64> {
    if !time.flags.contains(CMTimeFlags::Valid)
        || time.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
        || time.epoch != 0
    {
        return None;
    }
    ticks_to_ns(
        u64::try_from(time.value).ok()?,
        u64::try_from(time.timescale).ok()?,
    )
}

struct SurfaceLease(Retained<IOSurface>);

impl SurfaceLease {
    fn new(buffer: &objc2_core_video::CVPixelBuffer, (width, height): (u32, u32)) -> Result<Self> {
        ensure!(
            (
                CVPixelBufferGetWidth(buffer),
                CVPixelBufferGetHeight(buffer)
            ) == (width as usize, height as usize),
            "ScreenCaptureKit returned an unexpected frame size"
        );
        ensure!(
            CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA
                && !CVPixelBufferIsPlanar(buffer),
            "ScreenCaptureKit returned an unexpected pixel format"
        );
        let surface =
            CVPixelBufferGetIOSurface(Some(buffer)).context("Missing capture IOSurface")?;
        // IOSurfaceRef 与 IOSurface 可桥接。占用计数让系统在消费者读完前保留画面。
        let surface =
            unsafe { Retained::retain(ptr::from_ref(&*surface).cast_mut().cast::<IOSurface>()) }
                .context("Retaining IOSurface failed")?;
        surface.incrementUseCount();
        Ok(Self(surface))
    }

    fn read(&self, size: (u32, u32)) -> Result<RgbaImage> {
        let surface = &self.0;
        ensure!(
            (surface.width(), surface.height()) == (size.0 as isize, size.1 as isize)
                && surface.pixelFormat() == kCVPixelFormatType_32BGRA
                && surface.planeCount() == 0,
            "ScreenCaptureKit returned an unexpected surface layout"
        );
        let stride = usize::try_from(surface.bytesPerRow())?;
        let len = bgra_span(size.0, size.1, stride)?;
        ensure!(
            len <= usize::try_from(surface.allocationSize())?,
            "ScreenCaptureKit surface is smaller than its frame"
        );
        let lock = IOSurfaceLockOptions::ReadOnly;
        let status = surface.lockWithOptions_seed(lock, ptr::null_mut());
        ensure!(
            status == 0,
            "Locking ScreenCaptureKit surface failed: {status}"
        );
        let bytes = unsafe { slice::from_raw_parts(surface.baseAddress().as_ptr().cast(), len) };
        let rgba = bgra_to_rgba(bytes, size, stride);
        let status = surface.unlockWithOptions_seed(lock, ptr::null_mut());
        ensure!(
            status == 0,
            "Unlocking ScreenCaptureKit surface failed: {status}"
        );
        Ok(rgba)
    }
}

impl Drop for SurfaceLease {
    fn drop(&mut self) {
        self.0.decrementUseCount();
    }
}

#[derive(PartialEq)]
struct DisplayState {
    bounds: CGRect,
    pixels: (usize, usize),
    rotation: f64,
}

impl DisplayState {
    fn current(id: u32) -> Self {
        Self {
            bounds: CGDisplayBounds(id),
            pixels: (CGDisplayPixelsWide(id), CGDisplayPixelsHigh(id)),
            rotation: CGDisplayRotation(id),
        }
    }
}

pub(super) struct ScreenStream {
    stream: Retained<NSObject>,
    output: Retained<FrameOutput>,
    _queue: DispatchRetained<DispatchQueue>,
    frames: Arc<LatestFrames<Arc<CapturedSurface>>>,
    id: u32,
    display: DisplayState,
    size: (u32, u32),
    seen: u64,
}

impl ScreenStream {
    pub fn open(
        id: u32,
        source: (u32, u32),
        bounds: [f32; 4],
        controls: &[MacControlWindow],
        cancellation: &RegionCancellation,
    ) -> Result<Self> {
        autoreleasepool(|_| Self::connect(id, source, bounds, controls, cancellation))
    }

    fn connect(
        id: u32,
        source: (u32, u32),
        bounds: [f32; 4],
        controls: &[MacControlWindow],
        cancellation: &RegionCancellation,
    ) -> Result<Self> {
        let status_key = frame_key(c"SCStreamFrameInfoStatus")?;
        let display_time_key = frame_key(c"SCStreamFrameInfoDisplayTime").ok();
        let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
        let display = DisplayState::current(id);
        let logical = display.bounds.size;
        let region = region_layout(source, (logical.width, logical.height), bounds)?;
        let (filter, configuration) = display_configuration(id, controls, deadline)?;
        cancellation.check_recording_start()?;
        unsafe {
            let [x, y, width, height] = region.points;
            let rect = CGRect::new(CGPoint::new(x, y), CGSize::new(width, height));
            let _: () = msg_send![&*configuration, setSourceRect: rect];
            let _: () = msg_send![&*configuration, setWidth: region.pixels.0 as usize];
            let _: () = msg_send![&*configuration, setHeight: region.pixels.1 as usize];
            let _: () = msg_send![&*configuration, setPixelFormat: kCVPixelFormatType_32BGRA];
            let _: () = msg_send![&*configuration, setMinimumFrameInterval: CMTime::new(1, 30)];
            let _: () = msg_send![&*configuration, setQueueDepth: 3_isize];
            let _: () = msg_send![&*configuration, setShowsCursor: false];
        }

        let size = region.pixels;
        let clock = correlate_host_clock()?;
        let frames = Arc::new(LatestFrames::new());
        let output = FrameOutput::alloc().set_ivars(FrameOutputState {
            frames: Arc::clone(&frames),
            size,
            status_key,
            display_time_key,
            clock,
        });
        let output: Retained<FrameOutput> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("com.clippy.slint.screen-stream", DispatchQueueAttr::SERIAL);
        let stream = stream_with_output(&filter, &configuration, &output, SCREEN, &queue)?;

        let source = Self {
            stream,
            output,
            _queue: queue,
            frames,
            id,
            display,
            size,
            seen: 0,
        };
        request_running(&source.stream, true, deadline)?;
        cancellation.check_recording_start()?;
        source
            .frames
            .wait(0, deadline.saturating_duration_since(Instant::now()))?;
        cancellation.check_recording_start()?;
        source.check_display()?;
        Ok(source)
    }

    pub fn read(&mut self, demand: FrameDemand) -> Result<Option<RegionFrame>> {
        self.check_display()?;
        let (sequence, frame) = self.frames.wait(self.seen, FRAME_WAIT)?;
        if demand == FrameDemand::New && sequence == self.seen {
            self.frames.check_active()?;
            return Ok(None);
        }
        let pixels = frame.surface.read(self.size)?;
        self.frames.check_active()?;
        self.seen = sequence;
        Ok(Some(RegionFrame {
            pixels,
            time: frame.time,
        }))
    }

    fn check_display(&self) -> Result<()> {
        if !CGDisplayIsActive(self.id) || self.display != DisplayState::current(self.id) {
            let message = "Capture output disconnected or changed display mode";
            self.frames.publish(Err(message.into()));
            bail!("{message}");
        }
        Ok(())
    }
}

impl Drop for ScreenStream {
    fn drop(&mut self) {
        self.frames
            .publish(Err("ScreenCaptureKit session closed".into()));
        autoreleasepool(|_| {
            let _ = request_running(&self.stream, false, Instant::now() + STOP_TIMEOUT);
            unsafe {
                let _: bool = msg_send![&*self.stream, removeStreamOutput: &*self.output, type: SCREEN, error: ptr::null_mut::<*mut NSError>()];
            }
        });
    }
}

fn display_configuration(
    id: u32,
    controls: &[MacControlWindow],
    deadline: Instant,
) -> Result<(Retained<NSObject>, Retained<NSObject>)> {
    framework()?;
    let selection = request_selection(id, controls, deadline)?;
    let window_refs: Vec<&NSObject> = selection.windows.iter().map(|window| &**window).collect();
    let windows = if window_refs.is_empty() {
        NSArray::<NSObject>::new()
    } else {
        NSArray::from_slice(&window_refs)
    };
    let filter_class = class(c"SCContentFilter")?;
    let configuration_class = class(c"SCStreamConfiguration")?;
    unsafe {
        let filter: Allocated<NSObject> = msg_send![filter_class, alloc];
        Ok((
            msg_send![filter, initWithDisplay: &*selection.display, excludingWindows: &*windows],
            msg_send![configuration_class, new],
        ))
    }
}

fn stream_with_output(
    filter: &NSObject,
    configuration: &NSObject,
    output: &NSObject,
    kind: isize,
    queue: &DispatchQueue,
) -> Result<Retained<NSObject>> {
    let stream_class = class(c"SCStream")?;
    let stream: Retained<NSObject> = unsafe {
        let alloc: Allocated<NSObject> = msg_send![stream_class, alloc];
        msg_send![alloc, initWithFilter: filter, configuration: configuration, delegate: output]
    };
    let added: std::result::Result<(), Retained<NSError>> = unsafe {
        msg_send![&*stream, addStreamOutput: output, type: kind, sampleHandlerQueue: queue, error: _]
    };
    added.map_err(|error| {
        anyhow!(
            "Adding ScreenCaptureKit output: {}",
            error.localizedDescription()
        )
    })?;
    Ok(stream)
}

struct ShareableSelection {
    display: Retained<NSObject>,
    windows: Vec<Retained<NSObject>>,
}

// 只交接 ScreenCaptureKit 的只读显示器与窗口快照，NSWindow 与 SCStream 各留在所属线程。
unsafe impl Send for ShareableSelection {}

fn unique_item<T>(mut matches: impl Iterator<Item = T>, name: &str) -> Result<T> {
    let item = matches
        .next()
        .with_context(|| format!("ScreenCaptureKit did not find the {name}"))?;
    ensure!(
        matches.next().is_none(),
        "ScreenCaptureKit returned a duplicate {name}"
    );
    Ok(item)
}

fn check_control_owner(owner: Option<i32>) -> Result<()> {
    ensure!(
        owner.and_then(|pid| u32::try_from(pid).ok()) == Some(std::process::id()),
        "ScreenCaptureKit recording control does not belong to Clippy"
    );
    Ok(())
}

fn request_selection(
    id: u32,
    controls: &[MacControlWindow],
    deadline: Instant,
) -> Result<ShareableSelection> {
    let shareable = class(c"SCShareableContent")?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let control_ids: Vec<u32> = controls.iter().map(|control| control.0.get()).collect();
    let has_controls = !control_ids.is_empty();
    let completion = RcBlock::new(move |content: *mut NSObject, error: *mut NSError| {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            autoreleasepool(|_| unsafe {
                if let Some(error) = error.as_ref() {
                    Err(anyhow!("{}", error.localizedDescription()))
                } else {
                    let content = content.as_ref().context("Empty SCShareableContent")?;
                    let displays: Retained<NSArray<NSObject>> = msg_send![content, displays];
                    let display = unique_item(
                        displays.to_vec().into_iter().filter(|display| {
                            let display_id: u32 = msg_send![&**display, displayID];
                            display_id == id
                        }),
                        "capture output",
                    )?;
                    let mut excluded_windows = Vec::with_capacity(control_ids.len());
                    if !control_ids.is_empty() {
                        let windows: Retained<NSArray<NSObject>> = msg_send![content, windows];
                        let list = windows.to_vec();
                        for target_id in &control_ids {
                            let window = unique_item(
                                list.iter().filter(|window| {
                                    let id: u32 = msg_send![&***window, windowID];
                                    id == *target_id
                                }),
                                "recording control",
                            )?
                            .clone();
                            let application: Option<Retained<NSObject>> =
                                msg_send![&*window, owningApplication];
                            check_control_owner(
                                application.map(|owner| msg_send![&*owner, processID]),
                            )?;
                            excluded_windows.push(window);
                        }
                    }
                    Ok(ShareableSelection {
                        display,
                        windows: excluded_windows,
                    })
                }
            })
        }))
        .unwrap_or_else(|_| Err(anyhow!("ScreenCaptureKit source callback panicked")));
        let _ = sender.try_send(result);
    });
    unsafe {
        if has_controls {
            // 先选中尚未显示的窗口，采集开始后才允许辅助浮窗出现在桌面。
            let _: () = msg_send![shareable, getShareableContentExcludingDesktopWindows: false,
                onScreenWindowsOnly: false, completionHandler: &*completion];
        } else {
            let _: () =
                msg_send![shareable, getShareableContentWithCompletionHandler: &*completion];
        }
    }
    receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .context("Waiting for ScreenCaptureKit sources")?
}

fn request_running(stream: &NSObject, start: bool, deadline: Instant) -> Result<()> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |error: *mut NSError| {
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            autoreleasepool(|_| unsafe {
                error
                    .as_ref()
                    .map(|error| error.localizedDescription().to_string())
            })
        }))
        .unwrap_or_else(|_| Some("ScreenCaptureKit state callback panicked".to_string()));
        let _ = sender.try_send(error);
    });
    unsafe {
        if start {
            let _: () = msg_send![stream, startCaptureWithCompletionHandler: &*completion];
        } else {
            let _: () = msg_send![stream, stopCaptureWithCompletionHandler: &*completion];
        }
    }
    let action = if start { "start" } else { "stop" };
    if let Some(error) = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .with_context(|| format!("Waiting for ScreenCaptureKit to {action}"))?
    {
        bail!("ScreenCaptureKit {action} failed: {error}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;
    use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};
    use objc2_core_video::{
        kCVPixelBufferIOSurfacePropertiesKey, kCVReturnSuccess, CVPixelBufferCreate,
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    #[test]
    fn screen_capture_kit_requires_unique_sources_and_own_recording_window() {
        assert_eq!(unique_item([42].into_iter(), "control").unwrap(), 42);
        assert!(unique_item(std::iter::empty::<u32>(), "control").is_err());
        assert!(unique_item([42, 42].into_iter(), "control").is_err());
        assert!(check_control_owner(Some(std::process::id() as i32)).is_ok());
        assert!(check_control_owner(Some(0)).is_err());
        assert!(check_control_owner(None).is_err());
    }

    #[test]
    fn screen_capture_kit_video_start_observes_cancellation() {
        let cancellation = RegionCancellation::default();
        let worker = cancellation.clone();
        assert!(worker.check_recording_start().is_ok());
        cancellation.cancel();
        assert!(worker.check_recording_start().is_err());
    }

    #[test]
    fn screen_capture_kit_registers_its_runtime_types_without_starting_capture() {
        if stream_supported() {
            for key in [c"SCStreamFrameInfoStatus", c"SCStreamFrameInfoDisplayTime"] {
                assert!(!frame_key(key).unwrap().to_string().is_empty());
            }
            for name in [
                c"SCShareableContent",
                c"SCContentFilter",
                c"SCStreamConfiguration",
                c"SCStream",
            ] {
                class(name).unwrap();
            }
            let _ = FrameOutput::class();
        }
    }

    #[test]
    fn frame_display_time_converts_host_clock_units() {
        let host_sample = unsafe { CMClock::host_time_clock().time() };
        let ticks = unsafe { CMClock::convert_host_time_to_system_units(host_sample) };
        let host_ns = host_time_ns(host_sample).unwrap();
        assert!(display_time_ns(ticks).unwrap().abs_diff(host_ns) < 1_000);
        assert_eq!(
            host_time_ns(CMTime {
                value: -1,
                ..host_sample
            }),
            None
        );
        assert_eq!(
            host_time_ns(CMTime {
                flags: CMTimeFlags::Valid | CMTimeFlags::Indefinite,
                ..host_sample
            }),
            None
        );
    }

    #[test]
    fn iosurface_outlives_the_sample_and_releases_its_use_count() {
        let size = (3, 2);
        let properties = CFDictionary::<CFString, CFType>::empty();
        let attributes = CFDictionary::from_slices(
            &[unsafe { kCVPixelBufferIOSurfacePropertiesKey }],
            &[&*properties],
        );
        let mut buffer = ptr::null_mut();
        let buffer = unsafe {
            assert_eq!(
                CVPixelBufferCreate(
                    None,
                    size.0 as usize,
                    size.1 as usize,
                    kCVPixelFormatType_32BGRA,
                    Some(attributes.as_opaque()),
                    NonNull::from(&mut buffer),
                ),
                kCVReturnSuccess
            );
            CFRetained::from_raw(NonNull::new(buffer).unwrap())
        };
        let fill = CVPixelBufferLockFlags::empty();
        unsafe {
            assert_eq!(
                CVPixelBufferLockBaseAddress(&buffer, fill),
                kCVReturnSuccess
            );
            let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            for (row, bgra) in [[3_u8, 2, 1, 4], [7, 6, 5, 8]].into_iter().enumerate() {
                for column in 0..size.0 as usize {
                    ptr::copy_nonoverlapping(bgra.as_ptr(), base.add(row * stride + column * 4), 4);
                }
            }
            assert_eq!(
                CVPixelBufferUnlockBaseAddress(&buffer, fill),
                kCVReturnSuccess
            );
        }
        assert!(SurfaceLease::new(&buffer, (2, 2)).is_err());
        let frame = SurfaceLease::new(&buffer, size).unwrap();
        let surface = frame.0.clone();
        drop(buffer);
        let count = surface.localUseCount();
        assert!(count > 0);
        let rgba = frame.read(size).unwrap();
        assert_eq!(rgba.get_pixel(2, 0).0, [1, 2, 3, 4]);
        assert_eq!(rgba.get_pixel(2, 1).0, [5, 6, 7, 8]);
        drop(frame);
        assert_eq!(surface.localUseCount(), count - 1);
    }
}
