use clippy_platform::private_files;

#[cfg(all(
    any(target_os = "linux", target_os = "windows", target_os = "macos"),
    any(
        feature = "recording-playback-native-stream",
        feature = "speech-playback-native"
    )
))]
mod audio_output;
pub mod recording;
#[cfg(all(
    any(target_os = "linux", target_os = "windows", target_os = "macos"),
    feature = "speech-playback-native"
))]
pub mod speech;
