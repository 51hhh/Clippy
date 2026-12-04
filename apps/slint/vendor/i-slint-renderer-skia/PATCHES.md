# Clippy 本地补丁

基于 crates.io **i-slint-renderer-skia 1.19.0**。保留原 `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0` 许可与全部平台源码，仅修复 Linux `SoftwareSurface` 与 `SkiaRenderer` 在透明窗口与跨 DPI 缩放时的三个缺陷。

- 原始 `.crate` SHA-256：`8919b3fa7b4abb002d13648b4d3ad321c133feda0317f8bdeb9fb920a9a59bae`
- 原始 `software_surface.rs` SHA-256：`d98453d9e23237a70f12c5f75454d0d15515f66e553d771a93f92a61aac1f4ae`
- 原始 `lib.rs` SHA-256：`55094468101f847f23f60f5ee1284b32da8d7999b331b2d9cf8f8b96c433c24d`

## 1. 软件渲染表面保留预乘 Alpha 通道

修改文件：`software_surface.rs`

1. `SoftwareSurface` 保存来自 `Surface::new(..., transparent)` 与 `Surface::set_transparent` 的透明标志，并通过 `presentation_may_use_transparency()` / `bits_per_pixel()` 对外准确汇报 32 bpp / 24 bpp。
2. `SoftwareSurface::render` 向 Skia 传递 `skia_safe::AlphaType::Premul` 替代 `Opaque`。此前 `Opaque` 与 Wayland `Xrgb8888` 会丢弃背景 alpha，使所有 `background: transparent` 窗口（如 `PinnedWindow`、录屏控制窗、Portal 截屏层）呈现整块实心纯黑底与缺失阴影。

## 2. 分数缩放 damage 区域钳位与跨 DPI 全帧刷新

修改文件：`software_surface.rs`、`lib.rs`

1. `SoftbufferRenderBuffer::with_buffer` 在 `age == 0`（新建或刚按新尺寸重建的 `wl_buffer`）时强制整帧 `present()`；`age > 0` 时通过 `clamp_damage_rect` 将逻辑脏矩形乘以 `scale_factor` 后按 `0..width`、`0..height` 钳位，避免 `1.3333×` 等分数缩放向上取整越界触发 `DamageOutOfRange`。
2. `SkiaRenderer` 记录 `last_scale_factor` 并新增 `reset_partial_rendering()`：当 `scale_factor` 变化或 `resize` 发生时清空 `dirty_region_history` 并触发 `force_screen_refresh()`，确保跨屏切换时前后缓冲均完整重绘。
