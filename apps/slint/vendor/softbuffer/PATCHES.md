# Clippy 本地补丁

基于 crates.io **softbuffer 0.4.8**。保留原 `MIT OR Apache-2.0` 许可证、版本与全部平台源码，仅修复 Linux Wayland 后端在透明无边框窗口与跨屏幕 fractional DPI 切换时的两个缺陷。

- 原始 `.crate` SHA-256：`aac18da81ebbf05109ab275b157c22a653bb3c12cf884450179942f81bcbf6c3`
- 原始 `src/backends/wayland/buffer.rs` SHA-256：`4941b7c45bdc8e11dfd029b0c0931bd3c6caae4fef041b1f059d9d5c34623bdb`

## Wayland `Argb8888` 像素格式与尺寸变更 `age` 重置

修改文件：`src/backends/wayland/buffer.rs`

1. 将 `wl_shm_pool::create_buffer` 的格式由 `wl_shm::Format::Xrgb8888` 改为 `wl_shm::Format::Argb8888`（`WAYLAND_BUFFER_FORMAT`）。透明窗口（如 Slint `PinnedWindow` / `RecordingControlWindow` / portal `CaptureWindow`）在 compositor 侧启用 alpha 合成，普通不透明窗口则继续由 `winit` 提交全不透明区域标记，使透明留白与投影正确呈现而不再退化为黑底。
2. 在 `WaylandBuffer::resize` 重建 `wl_buffer` 并更新 `self.width` / `self.height` 后显式重置 `self.age = 0`。窗口在 `1.0×` 与 `1.3333×` 等不同缩放显示器之间移动时会改变物理缓冲区步幅（stride），若不重置 `age`，渲染器会误认为前后缓冲仍保持旧步幅内容而只局部重绘脏区，导致其余像素按错误步幅错位成横向条纹。
