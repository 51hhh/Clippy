pub mod capabilities;
pub mod capture;
pub mod clipboard;
pub mod file_dialog;
#[cfg(target_os = "linux")]
pub mod gnome_extension;
#[cfg(target_os = "linux")]
mod gnome_settings;
pub mod identity;
pub mod instance;
pub mod longshot_border;
pub mod paste;
pub mod paths;
pub use clippy_private_files as private_files;
pub mod recording_control;
pub mod session;
pub mod shortcuts;
pub mod startup;
pub mod tray_watcher;
#[cfg(target_os = "windows")]
mod windows_events;
