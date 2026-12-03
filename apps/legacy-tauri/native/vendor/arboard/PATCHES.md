# Clippy 本地补丁

基于 crates.io **arboard 3.6.1**。保留原 MIT / Apache-2.0 许可证、版本、所有平台及示例源码；行为补丁涉及 X11 与下述 Windows CF_HTML / 图片读取边界，macOS 与 Wayland 只有不改变行为的弃用 API 对齐（见「跨平台弃用 API 对齐」）。`Cargo.toml.orig` 保留发布包原件，当前 normalized `Cargo.toml` 的测试适配在下文说明。

- 原始 `.crate` SHA-256：`0348a1c054491f4bfe6ab86a7b6ab1e44e45d899005de92f58b3df180b36ddaf`
- 原始 `src/platform/linux/x11.rs` SHA-256：`57058170d748f75df9081dc2d886e8a2fa4fa9ca46af09c37bc5eda36309c053`
- 原件来自 Cargo registry 的同版本包；未引入外部 fork。上游单格式 public API 保持，新增的 Windows 专用配对方法见下文。

## 写完成屏障

`X11 Inner::write` 对 `set_selection_owner` 返回的实际 `VoidCookie` 调用 `check()`，等待服务器完成写连接请求并传播错误，保留原 `flush()`。原先只有 flush；另一连接 roundtrip 不能证明写连接已完成，watcher 可能先读取内部文本并消费抑制、下一轮才收到 SelectionNotify，从而把 OCR / 译文重新录入历史。

## 显式连接 X11

Linux 的 `Clipboard::new_x11` 供已经判定会话类型的 Clippy 平台层使用。显式 X11 会话只连接
X11 剪贴板，即使启动环境带有 Wayland 变量。既有 `Clipboard::new` 保留自动选择。

## 格式协商

有些 owner 对不支持的 HTML 请求照样返回当前文本。收到与请求不符的属性类型时，该格式标记为不可用，调用方仍能继续请求文本或图片。新版 Xvfb 桌面回归用真实的 xclip owner 覆盖这个路径。

## 大图 INCR

原提供端将整张 PNG 一次写入 X property。高熵 4K / 8K 超过 X server 单次请求上限，独立 arboard 与 xclip 读取均失败。`src/platform/linux/x11/incr.rs` 增加服务事件循环驱动的发送状态机：

- 根据实际 maximum_request_bytes 扣除协议头和 padding 决定 direct / INCR，每块最多 1MiB。等待 requestor 删除属性后再推进，最终零长度块也需确认。
- 最多 4 个活动传输，独立不可变 payload 快照合计 256MiB；同图多 reader 共享 `Arc`。空闲 4s、总 30s 截止，不阻塞服务事件循环等待单个接收者。
- selection 替换和 SelectionClear 保留已接受请求的旧快照；所有目标在分派前统一拒绝活动 `(requestor, property)` 冲突。requestor 销毁只回收其传输，同窗口多 property 的最后一个结束才恢复旧事件 mask；自有窗口销毁才终止服务。
- handover 初始握手最多 4s，开始传输后共享 30s 总预算；不消费由空闲超时提前唤醒。manager 通知到达后仍须等待实际数据及最终零块确认，失败清理残留属性，不能把半张图作为成功结果。
- 接收端先读取零长度属性 metadata，在分配 body 之前检查预算；INCR header 只允许一个 u32，数据按剩余 256MiB 预算读取并拒绝 `bytes_after`。原 10ms 分块截止改为 4s 空闲 / 30s 总截止，兼容合法慢接收链路。
- `x11.rs` 的 `image::io::Reader` 改为等价 `image::ImageReader`，仅消除已锁定 image 0.25 的弃用警告。

上述 X11 补丁没有改变 Windows / macOS / Wayland 实现、PNG 编码参数或像素。256MiB 是压缩传输及保留快照预算，不是 PNG 解码像素预算。超时约束针对正常运行 X server 上停滞的 requestor，不提供挂死 X server 的系统 I/O 超时保证。

## Windows HTML 与替代文本共用一次打开

`WIN-CLIP-SNAPSHOT-01`：Clippy 的 watcher 用限 Windows 的隐藏扩展 `Get::html_with_text`
读取 HTML 和可选替代文本。平台 adapter 把原 OpenClipboard guard 交给 `html::read_with_text_guard`，
同一 guard 覆盖原 HTML/文本解码，成功、错误和展开时由原 RAII 释放；不再次打开剪贴板，
不依赖 sequence 是否可用或何时增长。无效/空 HTML 的普通文本/图片回退仍由 watcher 处理；
有效 HTML 的替代文本失败返回 None，空文本返回 Some("")。旧单格式 API、CF_HTML parser、
文本转换与其它平台源码/协议保持，没有新增依赖或 SDK feature。

`read_html_locked` 在同一个 guard 中检查 `HTML Format` 是否存在。普通文本或图片只提供自身格式时，
返回 `ContentNotAvailable` 让调用方继续读取。格式存在但读取失败仍报告读取错误。

七项 guard 生命周期/返回值回归加入已有 `platform::windows::html::tests` 过滤入口；
受控 guard /回调不访问系统剪贴板，不能代替真实并发复制、延迟渲染提供者或其它平台验收。
需求与分层证据见 `docs/superpowers/specs/2026-10-02-windows-clipboard-snapshot.md`。

## Windows CF_HTML 片段边界

`WIN-CF-HTML-01`：锁定 clipboard-win 5.4.1 的 `raw::get_html` 只校验片段长度，不校验结束偏移
是否落在实际 GlobalSize 内，随后以裸指针复制。Windows `Get::html` 改用 `raw::get_vec` 获取
实际字节，再交给 `src/platform/windows/html.rs` 的安全切片解析，不再调用该不安全的片段路径。
必须同时提供十进制 StartFragment/EndFragment；越界、倒序、缺字段、负数、非数字、溢出和
切断 UTF-8 字符均返回 ConversionFailure。合法 UTF-8 字节偏移、零填充、CRLF/LF/CR、
可选上下文及实际 wrap_html 的原样 Unicode 片段有离线回归。HTML 写入与 public API 不变。

未修改 registry 包、Cargo.lock、原始 `.crate` 来源或许可证；原始 windows.rs 仍可从上述
arboard 3.6.1 发布包复核。本补丁仅关闭 arboard 的调用路径，不声明 clipboard-win 其它调用安全。
不处理总分配预算，也不替代实际 Windows 富文本互操作、X11/macOS 原生检查或同 SHA CI。

```sh
# 全部为离线字节与生产接线合同，不读写系统剪贴板。
cargo test --locked --manifest-path apps/legacy-tauri/native/Cargo.toml -p arboard --lib platform::windows::html::tests
```

默认 Cargo 成员不运行依赖的单元测试，因此 Windows PowerShell 门禁和 Windows Native CI
显式运行上述定向组，不执行上游桌面测试。升级 arboard/clipboard-win 时须复核并决定移除或重放。

## Windows 图片解码前尺寸预算

`WIN-CLIP-IMAGE-BUDGET-01`：`src/platform/windows/image_limits.rs` 在 PNG / CF_DIBV5
共用的整图解码入口先拒绝零尺寸、单边超过 16,384 或超过 40,000,000 像素的图片，
再进入 DynamicImage::from_decoder。与 Clippy watcher 的后置检查保持相同阈值；原检查
发生在 arboard 已分配像素之后。PNG 构造阶段也通过 with_limits 在 read_info 前限制单边尺寸。
合法 4K、8K、精确预算边界只做元数据合同；小 8/16-bit PNG 保留 RGBA8 像素和透明度。
故障注入跟踪同一入口的 read_image 调用，测试缓冲区固定四字节，无真实超大分配或桌面调用。

```sh
cargo test --locked --manifest-path apps/legacy-tauri/native/Cargo.toml -p arboard --lib platform::windows::image_limits::tests
```

Windows 本机门禁与 Native CI 显式执行这七项；Cargo 版本、锁文件、写入与其它平台路径不变。
该预算只约束整图像素尺寸，不是编码数据、PNG 元数据、16-bit 中间缓冲区或进程峰值内存上限。
扩展运行上游 image_data 三项时，Firefox 和颜色转换通过，Chrome DIB 夹具失败；同一夹具在
cf59157 原源码也失败（UnexpectedEof）。这是另行保留的 W22，未隐藏、标记 ignored 或计入通过；
现有 Chrome 头部修正逻辑未改。该历史失败由下节 WIN-DIBV5-PIXEL-01 独立修复，
不改写预算源码 531d791 的扩展失败证据，真实 Chrome 桌面互操作仍未验。

## Windows DIBV5 显式像素偏移

`WIN-DIBV5-PIXEL-01` / W22：锁定 image 0.25.10 的无文件头 V5 bitfields 读取在头末尾
额外跳过 12 字节。Chrome 小图因此 UnexpectedEof；足够长的尾部则可掩盖成成功错图。
`src/platform/windows/dib.rs` 借用原 DIB 构造 Read/BufRead/Seek 文件视图，只补 14 字节
BMP 文件头并显式写入头/颜色表后的 bfOffBits，再使用同一 BmpDecoder::new。
不复制整份 DIB，不改变像素转换、Chrome alpha 修正或其它平台，不修改依赖版本与锁文件。
严格要求完整 V5 头并拒绝颜色表越界；原 Chrome/Firefox 夹具与断言保持原样。

```sh
cargo test --locked --manifest-path apps/legacy-tauri/native/Cargo.toml -p arboard --lib platform::windows::image_data::
cargo test --locked --manifest-path apps/legacy-tauri/native/Cargo.toml -p arboard --lib platform::windows::dib::tests
```

Windows 门禁和 Native CI 显式执行五项 DIB 像素合同及三项文件视图合同；另有预算七项与
CF_HTML 原九项及新增 guard 七项，共 31 项 Windows 纯单元测试。Read/BufRead 跨头、Seek EOF/负位置、调色板、
顶/底向、尾部及透明度均离线验证；没有系统剪贴板或桌面调用。
升级 image 时须复核额外跳转是否已修复，并复跑这些合同决定移除文件视图；不能改夹具掩盖偏移。
真实提供者、Office 消费、颜色管理、Windows 10/多屏及新 SHA 跨平台 CI 不由这些合同证明。

## 跨平台弃用 API 对齐

`[patch.crates-io]` 的 arboard 覆盖是无条件的，三平台都编译此目录，因此 macOS / Wayland 源码也必须满足主项目的 `cargo clippy --all-targets -- -D warnings`。上游 3.6.1 是按更早的 objc2 / image 写的，在本仓库锁定的 objc2 0.6.4 + objc2-app-kit 0.3.2 + objc2-core-graphics 0.3.2 + image 0.25 下会产生弃用与 `unused_unsafe` 告警，在 `-D warnings` 下即编译失败。以下改动只换调用形式，不改变参数、所有权语义或像素：

- `osx.rs::image_from_pixels`：`CGDataProviderCreateWithData` / `CGColorSpaceCreateDeviceRGB` / `CGImageCreate` 换成 objc2-core-graphics 0.3 的关联方法 `CGDataProvider::with_data` / `CGColorSpace::new_device_rgb` / `CGImage::new`（旧自由函数只是同签名的弃用别名，返回同样的 `Option<CFRetained<_>>`）；已弃用的 `CGBitmapInfo::ByteOrderDefault` 换成 `CGBitmapInfo(CGImageByteOrderInfo::OrderDefault.0)`，位模式不变（`0 << 12`）。
- `osx.rs`：`new_device_rgb`、`NSImage::initWithCGImage_size`、`NSPasteboard::{clearContents, pasteboardItems, writeObjects}`、`NSPasteboardItem::stringForType`、`NSURL::{path, fileURLWithPath}` 及 `ns_string!` 常量版 `setString_forType` 在锁定版本中已是安全函数，去掉这些 `unsafe` 块。仍需 unsafe 的调用一律保留：访问 `NSPasteboardType*` 全局静态、`dataForType`、`as_bytes_unchecked`、`msg_send!`。
- `osx.rs` / `wayland.rs`：`image::io::Reader` 改为 `image::ImageReader`，与 X11 侧一致。

`wayland.rs` 在非默认 feature `wayland-data-control` 之后，Linux 门禁编译不到它；此处与 macOS 一并修正，避免启用该 feature 时再次变红。升级 objc2 / image 时须重新核对本节，安全性判断随绑定版本变化。

## 可维护测试门禁

主项目 workspace 显式包含此库、默认成员仅 Clippy；普通 `cargo test` 不运行依赖测试。仅测试用 `env_logger` 从上游 0.10.2 改为复用主锁文件已有的 0.11.10，所有已有生产依赖版本及默认 features 不变。workspace 会锁住原有未启用的可选 `wl-clipboard-rs 0.9.3` 及其 `fixedbitset 0.5.7`、`os_pipe 1.2.3`、`petgraph 0.8.3`、`tree_magic_mini 3.2.2`；它们未加入默认编译图。构建与测试统一使用仓库根目录的 `Cargo.lock`，此目录的上游 Cargo.lock 仅保留来源记录，不是 Clippy 门禁锁文件。

上游 `src/lib.rs::tests::{all_tests, multiple_clipboards_at_once}` 标记 ignored，避免显式运行此库的默认单元测试意外访问桌面；没有改变这些测试内容。Linux `SetExtLinux::clipboard` 的剪贴板写入 doctest 改为 `no_run`（仍编译），防止 `cargo test --workspace` 执行示例写入。`.gitignore` 仅增加对原版 examples 的局部保留，避免根研究目录忽略规则遗漏 Cargo 的示例 targets。上游 `autotests=false` 保留；正式协议测试位于主项目 `tests/x11_clipboard_transfer.rs`，由 Cargo 自动发现，文件仅 Linux 编译、所有原生测试默认 ignored 且要求显式隔离环境。

```sh
# 纯状态测试，不连接桌面；3 passed，原生预算测试 ignored。
cargo test --locked --manifest-path apps/legacy-tauri/native/Cargo.toml -p arboard --lib platform::linux::x11::incr::tests::
# 新建私有 Xvfb，运行协议、接收预算及 watcher 抑制回归；需要 xvfb / xauth / xclip。
./scripts/test-x11-clipboard.sh
```

脚本接入 `ci-local.sh` 和 Linux CI；Windows / macOS 不执行。覆盖高熵 4K / 8K 的独立进程与 xclip 逐像素互操作、慢 chunk、多 reader、selection 更换、同 key 冲突、销毁 / 不消费回收、完整 handover 及后续小文本。预算 / 快照 / 总截止为纯 unit；写屏障回归覆盖受控写序、内部抑制和外部同内容再次置顶。

详细红绿证据及独立复审记录保存在本地工作区，不随仓库分发。升级 arboard 时必须逐项核对写完成、INCR 生命周期及预算边界，并复跑上述门禁后决定移除或重放补丁。
