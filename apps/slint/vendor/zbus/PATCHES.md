# Clippy 本地补丁

基于 crates.io **zbus 5.19.0**。保留原 `MIT` 许可证、版本与源码结构，仅修复同时启用 `async-io` 与 `tokio` 特性时在启动期错误初始化多核 Tokio 线程池的问题，并添加独立 `[workspace]` 边界以便根工程通过 `[patch.crates-io]` 使用。

- 原始 `.crate` SHA-256：`5db4be7c075cb421e4b7ee645541604239bd243ba7c357511f4ff3a74b555907`
- 原始 `src/connection/builder.rs` SHA-256：`60c04930d8e581f349951ad95322f21ac9bc9cbdddb2fe9cfee3d02ac1999fdb`
- 原始 `src/utils.rs` SHA-256：`8833b8c5f190bc4c01970268dc41778f0419aa4a6968ef1f4a92ee34ba0e8e6a`

## 1. `async-io` 内部驱动线程直接调用 `async_io::block_on`

修改文件：`src/connection/builder.rs`（`#[cfg(feature = "async-io")] fn start_internal_executor`）

`i-slint-backend-winit` 与 `ksni` 在非 Tokio 上下文使用 `zbus`（命中 `async-io` 后端）。原实现中 `zbus::Connection executor` 线程调用了 `crate::utils::block_on(...)`，当工作区因 `ashpd` 同时启用了 `zbus/tokio` 时会误触全局 `TOKIO_RT` 多核池初始化。现直接改为 `async_io::block_on(...)`，确保纯 `async-io` 后端驱动线程不触发任何 Tokio 运行时或 worker 线程。

## 2. 限制 `utils::block_on` 回退池仅创建单 worker 线程

修改文件：`src/utils.rs`（`#[cfg(feature = "tokio")] pub fn block_on`）

原实现虽在 `.expect(...)` 中写明 `"launch of single-threaded tokio runtime"`，却调用了未限线程数的 `tokio::runtime::Builder::new_multi_thread()`，导致首次调用（如后续通过 `keyring` / `secret-service` 访问密钥链）会按宿主逻辑核数拉起大量常驻 `tokio-rt-worker` 线程（18 核宿主即 18 个空闲线程）。现显式补充 `.worker_threads(1)` 使其真正只保留单个后台工作线程。
