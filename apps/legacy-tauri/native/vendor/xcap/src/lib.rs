mod error;
mod monitor;
mod video_recorder;
mod window;

#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows/mod.rs"]
mod platform;

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
#[path = "linux/mod.rs"]
mod platform;

#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
mod platform;

#[cfg(target_env = "ohos")]
#[path = "ohos/mod.rs"]
mod platform;

pub use image;

pub use error::{XCapError, XCapResult};
pub use monitor::Monitor;
#[cfg(all(target_os = "windows", feature = "wgc"))]
pub use platform::wgc_region_reader::{WgcRegionCancel, WgcRegionFrame, WgcRegionReader};
pub use window::Window;
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub use window::WindowSnapshot;

pub use video_recorder::Frame;
pub use video_recorder::VideoRecorder;
