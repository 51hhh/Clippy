# Clippy v0.2.0 功能迁移收尾方案

需求 ID `SLINT-MIGRATION-CLOSURE-01`。核对基线为 2026-11-25 本地 `dev` 的 `9db24d4`。
本页落实既有迁移规格和原生实现计划。开发继续在当前 `dev` 串行推进，每阶段保留可单独验证和回退的提交。旧版按需维护，日常门禁以新版和共享 Rust 层为主。
[上位规格](../specs/2026-11-23-slint-ui-migration.md) · [原生实现计划](2026-11-24-slint-native-implementation-plan.md)

## Goal

在 Slint 1.19.0 上完成日常剪贴板、快速截图、贴图、自动长截图、区域录屏与库内回放、离线结构化 OCR、
图片翻译和旧版升级。以实际安装包证明这些流程可用，保持现有快照、数据和空闲内存合同。

## 当前进度与缺口

本地基线上有 Linux 完整门禁 11 项通过、深浅主题各 24 项 X11 交互检查、Openbox 设置拖动与查看器缩放证据。
GitHub `dev` 仍指向 #27 的合入提交 `abfdeb5`。之前的安装包、三平台 CI 和内存数字各自对应较早提交，
版本切换时要补齐同一发布 SHA 的证据。 [本轮界面验收](2026-11-23-slint-ui-migration-plan.md#整体界面对照与验收) · [远端 dev 合入提交](https://github.com/51hhh/Clippy/commit/abfdeb5c2dc9557dde07e0cb674f897d8416eb25)

| 功能 | 当前 Slint | 收尾内容 |
| --- | --- | --- |
| 托盘、快捷键、设置 | 按需窗口、单实例、三类快捷键、六主题、平台权限入口。设置支持录制、即时改键、失败回滚、原生文件选择、OCR 诊断和确认后清理非收藏历史，Portal 管理的键位同步到界面。跟随系统、简体中文和英文已接入 | 原生托盘、快捷键、系统配置入口、语言和权限态实机验收。补更新入口。 [设置调用](../../../apps/slint/src/app/settings.rs) · [旧设置](../../../apps/legacy-tauri/frontend/settings.html) |
| 剪贴板和自动粘贴 | Unicode、HTML、透明 PNG、检索、收藏、删除、敏感项保护。X11 用 XFixes 唤醒入库，Windows 用系统剪贴板通知并保留序列号校验，macOS 继续轮询 `changeCount` | 核对 Wayland 原生应用间的读写和授权恢复。短时间多次复制、退出数据所有权、焦点失效和 Windows 通知时延要在安装包内验证。 [平台剪贴板](../../../crates/clippy-platform/src/clipboard.rs) · [剪贴板工作线程](../../../apps/slint/src/app/clipboard.rs) |
| 冻结截图 | X11 root、GNOME Mutter 原始帧、其他 Wayland 的 wayshot、Windows xcap/WGC 单帧、macOS xcap/CoreGraphics。选区使用单输出源像素 | 复测 v5 速度与 GNOME 瞬时菜单。补窗口速选、旋转和混合 DPI 验收。跨屏选区和合成是原生计划中的新增目标，先固定输出坐标尺度。保留系统截图导入和延时截图。 [平台采集](../../../crates/clippy-platform/src/capture.rs) · [GNOME v5 合同](../specs/2026-10-23-gnome-capture-fast-path-rollback.md) |
| 标注、查看器、贴图 | 截图层有五个内联工具。编辑器可做更多标注。查看器支持缩放拖动。贴图、修订、工作区分组和缩略图已接入 | 恢复高频内联笔、文字、马赛克等实际入口与撤销/重做。窗口速选和扫码结果交互按旧操作验证。贴图跨屏缩放、层级和重启位置恢复做原生验证。独立查看器持久化工程按现有修订合同接入。 [截图窗](../../../apps/slint/ui/capture.slint) · [编辑器控制](../../../apps/slint/src/app/editor.rs) · [贴图状态](../../../apps/slint/src/app/pins.rs) |
| 长截图 | 手动追加、撤销、四向自动滚动、边界判停和取消已接入，控制窗可直接复制、保存、贴图或打开编辑器 | 继续验收原生 Windows、macOS 和实体 Wayland。KDE 支持单旋转屏自动滚动，工作区授权时可重新选屏手动追加。 [现有控制器](../../../apps/slint/src/app/longshot.rs) · [旧版自动滚动](../../../apps/legacy-tauri/native/src/capture/longshot/auto_scroll.rs) |
| 区域录屏、回放与朗读 | VP9/WebM、暂停/继续、恢复与导出已接入。X11 有选区外浮窗，Windows 10 2004 和 macOS 12.3 起可用原生捕获排除。Wayland、WGC、ScreenCaptureKit 已接入原生帧时间。Linux/Windows 可选系统音源、麦克风或混音。macOS 13 起可选系统声，15 起可选麦克风或混音。原生音频输出供录屏回放和文本朗读共用，Linux 已验证 WebM 和旧版 MJPEG AVI | 验收各平台安装包、朗读取消和实际设备的长时同步。验收 Windows/macOS 浮窗排除的实际像素、其他平台的排除能力、设备移除、macOS 授权和三平台有声长录。 [录屏入口](../../../apps/slint/src/app/recording.rs) · [媒体模块](../../../crates/clippy-media/src/recording/mod.rs) |
| OCR、扫码、图片翻译 | Tesseract TSV 有行框、置信度及段落。配置可用时调用旧增强引擎。打开图像文字窗后可选行、选段及翻译，合适的译文已有覆盖层，长译文留在侧栏 | 打包可分发的离线引擎、补可靠多栏/暗色/旋转排版。统一结果缓存和坐标，补快捷入口和多段按需翻译。扫码从结果文本扩展到共享模型已经提供的位置与逐项操作时，复用真实字段。 [OCR 接口](../../../crates/clippy-vision/src/lib.rs) · [译文回填](../../../apps/slint/src/app/vision.rs#L342) |
| 预览、工具与归档 | 图片、有限 HTML/Markdown、编解码工具、翻译历史、手动 tmux 捕获、统计、归档导入导出 | 复验旧版实际使用的代码高亮、复杂表格、链接和译文管理。按对照结果补齐入口。归档沿用现有校验合同和 SQLite schema。 [预览解析](../../../apps/slint/src/app/preview_document.rs) · [工具窗口](../../../apps/slint/src/app/tools.rs) · [归档入口](../../../apps/slint/src/app/settings.rs#L509) |
| 安装、更新与数据 | semver 分流已实现。Slint 有 QA 身份、安装器及草稿发版。首次正式启动会备份配置和数据库，Linux 早期已验证解包运行和备份恢复 | 真实安装器原位升级、旧 updater 取包验签、正式签名/公证策略、失败回滚以及新版自主更新。核对 QA 与生产身份、实际最低系统版本和无 WebView。 [升级备份](../../../apps/slint/src/app/upgrade.rs) · [发行草稿](../../../.github/workflows/release.yml#L813) |

## Requirements

- 普通截图性能以同机、同画面 v5 路径为对照。截图、滚动截图与录屏共享帧坐标和平台适配，分别按动作选择单帧或持续会话。
- 保留 SQLite/FTS、图片修订、长图拼接评分、VP9/Opus 录制与恢复数据格式。以现有解码像素、对照语料和时间线用例控制回归。
- 复制完成、目标窗口确认和输入授权有独立状态。Wayland 按实际 compositor 与 Portal 能力暴露功能，持久授权由用户和系统授予。
- 大图、编解码、媒体及 OCR 资源按操作启动，使用有界队列。Linux 固定真实桌面按既有口径连续测量五次空闲进程树总 PSS，每次小于 50 MiB。另记冷热启动、开窗/关窗、OCR、长截图、录屏及回放的峰值和释放。 [既有性能门槛](2026-11-24-slint-native-implementation-plan.md#性能数据和验收材料)
- `v0.2.0` 预发布及以上走 Slint，低版本 tag 走 Tauri。生产标识、数据目录和正式旧版升级能力继续按上位规格验收。

## 已定方向与需要重新选型的部分

### UI 渲染和空闲内存

Slint 1.19.0 和 Winit 保持。基线包使用 FemtoVG，Linux x64 正式和默认 QA 候选现已切换到 Skia 软件渲染。
旧 Release 在实际 GNOME 空托盘测到 18.11–18.61 MiB，
但旧 deb/X11 样本打开设置 113.10 MiB、关闭后 12 秒仍为 113.64 MiB。同一早期双 renderer 候选中，FemtoVG
开/关设置为 103.57/104.13 MiB，Skia 软件路径为 24.00/23.43 MiB。4K 虚拟 GNOME 的早期热态覆盖层 P95
为 Skia 161.0 ms、FemtoVG 289.6 ms。用这些结果确定调查优先级，用最新同 SHA 同机器实验决定正式 renderer。
Skia 的 CPU 渲染路径与 Slint 的独立 software renderer 是两套实现。 [历史测量](2026-11-24-slint-native-implementation-plan.md#当前进度) · [Slint Winit 渲染选项](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/)

优先检查关闭最后一个窗口后仍持有的 renderer 资源、字体缓存和纹理。FemtoVG 与 Skia 用同一 UI、屏幕、
主题和输入测启动到托盘、首开、关窗 12/60 秒与截图响应。另用 Windows/macOS 验证中文、透明贴图、
阴影及 DPI。正式安装包选用一个通过显示与打包验证的 renderer。资源保留超过预期时记录 CPU/GPU 占用、窗口存活和缓存归属。

### 截图到剪贴板和磁盘

优先沿用 GNOME v5 的 `gsd-media-keys → D-Bus → Mutter RecordArea → PipeWire`。v6 整舞台 PNG 在应用
收到请求前增加了同步工作，旧版已经回退。日历、快速设置、概览和托盘菜单需分别记录按键是否到达、首帧
是否有目标、覆盖层何时可以框选。对易收起菜单沿用延时冻结或系统截图，只有保持菜单且同机延迟达标的
Shell 内快照候选才进入快速入口。 [v5 回退决策](../specs/2026-10-23-gnome-capture-fast-path-rollback.md) · [系统截图 Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html)

Windows 优先复用 vendored WGC 的现有帧池能力。单帧对照只改读回与对象生命周期。持续抓取在同一任务内
保留 D3D11 设备和帧池，验证显示源关闭和 DPI。macOS 14+ 对照 `SCScreenshotManager`，12.3–13 用
`SCStream` 获取首帧，持续任务用 `SCStream`。正式包仍标注 11.0，旧系统单帧与启动验证是兼容边界。
Linux X11 继续复用 XRandR/root。KDE/其他 Wayland 的单帧按实际协议能力跑通，持续采集选 ScreenCast Portal
授予的 PipeWire 流，第一版先用共享内存。DMA-BUF 在后续对照读回、同步和兼容收益。
[当前持续采集代码](../../../crates/clippy-platform/src/capture.rs#L122) · [Windows WGC](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture) · [Apple ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos) · [Apple 单帧 API](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager?changes=_8) · [ScreenCast Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)

保持现有后台 PNG 流式写入、同目录临时文件、同步与原子提交。先核算冻结像素到 Slint 的
`SharedPixelBuffer::clone_from_slice`、裁切与剪贴板监听再读回的实际内存和编码次数。标准 4K RGBA 单份约
31.6 MiB。优先减少全屏复制，只把需要 CPU 像素的区域读回。导出路径根据消费者格式编码。改压缩器或
存盘耐久性有实际收益和等像素证据后再定。 [截图缓冲和原子输出](../../../apps/slint/src/app/capture.rs)

### 剪贴板授权与输入

保留 arboard 已接好的各平台格式和私有数据规则。Windows 优先把读发生在 `WM_CLIPBOARDUPDATE`，继续用
序列号防止一次读取混入两代数据。X11 用 XFixes 事件唤醒原线程并保留有界 INCR，macOS 按
`NSPasteboard.changeCount` 做轻量观测。Wayland 的 data-control 读写和通知走同后端，XWayland 与前台
读写按真实能力呈现。Clipboard Portal 是已授权会话的扩展。 [Windows 通知](https://learn.microsoft.com/en-us/windows/win32/api/Winuser/nf-winuser-addclipboardformatlistener) · [Apple changeCount](https://developer.apple.com/documentation/appkit/nspasteboard/changecount) · [Wayland data-control 协议](https://github.com/wayland-mirror/wayland-protocols/blob/main/staging/ext-data-control/ext-data-control-v1.xml) · [Clipboard Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html)

Wayland 先跑清除授权、恢复 token、拒绝后继续复制的实际场景。此前 GNOME 实测清除后曾无法再次弹出授权，
须用本次 SHA 复验后再决定是否给工作线程独立 D-Bus 连接。当前 RemoteDesktop 粘贴有 120 ms 等待并逐次
发送按键。等焦点交接和剪贴板写入可观测后，再把等待替换为状态同步。具备能力时比较同一授权会话的
`ConnectToEIS` 与 `Notify*`，每个会话选一种。平台无法可靠确认粘贴目标时，保留已复制结果并提示用户。
[当前 Portal 粘贴](../../../crates/clippy-platform/src/paste/portal.rs#L87) · [RemoteDesktop Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)

### 长截图和媒体

继续用现有四向拼接、判歧义、撤销和图像预算。自动滚动以旧输入适配与取消合同为基础，用目标 ROI 的
更新及稳定帧判定逐步替换固定等待。单任务保持一条读帧会话。原生输入权限不足时保留手动追加。目标窗口
变化、用户夺回鼠标或授权撤回时结束新输入并回收会话。

录制保持 VP9/Opus/WebM 和可恢复分段。视频接口当前在区域抓取返回后打本机会话时间戳。接连续源时优先保留
原生采集时刻，并显式映射到共享会话时钟。音频时间戳验证既有 PipeWire/WASAPI 合同，补 macOS
ScreenCaptureKit 系统声与版本允许的麦克风。Linux 虚拟源旧样本没有交付 `SPA_META_Header`。查真实
设备与版本的协商结果，必要时把 graph 时钟推导作为单独提案，验证设备延迟、暂停/继续与长时漂移。
浮窗由已有安全区域/排除能力决定，Windows 比对实际 `WDA_EXCLUDEFROMCAPTURE` 支持与输出像素。
[Linux 音频合同](../specs/2026-09-22-recording-linux-audio.md) · [macOS 音频合同](../specs/2026-09-22-recording-macos-audio.md) · [Windows 浮窗排除](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)

先用 GStreamer `playbin + appsink` 验证按需嵌入 Slint 的有声播放、seek、结束反馈与释放，并核对三平台
运行库和插件闭包。轻量对照复用 libvpx/Opus 解码，验证可 seek 的 WebM 解复用、系统音频输出和时钟。
用最终文件、独立恢复分段及合并结果验证两条路径，按干净安装、首帧、seek 响应、同步和包体选一个。
控制器只向 Slint 交付有界帧和状态，换片或关闭时释放资源。硬编和容器切换单独评估。
[现有回放及缩略图](../../../apps/slint/src/app/recording.rs#L858) · [GStreamer playbin](https://gstreamer.freedesktop.org/documentation/playback/playbin.html) · [GStreamer appsink](https://gstreamer.freedesktop.org/documentation/app/appsink.html)

朗读音频也用干净安装验证。优先复用选定播放器的音频输出与取消路径，检查关闭文本工具后音频及时停止。
[现有朗读入口](../../../apps/slint/src/app/tools.rs#L186)

### OCR、排版与翻译

OCR 第一候选保持 **PP-OCRv6 small + Rust worker + ORT CPU**。仓库历史 UI 压力集里，small 的 Python
sidecar 冷 P95/峰值 RSS 为约 384 ms/191 MiB，medium+medium 约 1,065 ms/379 MiB，且原始 CER、空白
F1 和检测 Hmean 有回退。这些是固定旧语料和 Python 进程数据。新 Rust 端以同模型几何和文字对照重新测量。
[仓库 OCR 档位 A/B](../../reviews/2026-09-18-ocr-quality-baseline.md#pp-ocrv6-small--medium-分阶段-ab) · [PaddleOCR v6 官方模型](https://www.paddleocr.ai/latest/en/version3.x/algorithm/PP-OCRv6/PP-OCRv6.html)

先验证 `oar-ocr` 的 PP-OCRv6 预设能否复用检测、裁切与识别，保留 Clippy 的 `StructuredOcr`、源坐标、
敏感项规则和段落排序。在固定的本地模型、字典与最小特性组合上测试兼容性。差分通过后接入。出现难以消除的
差异时，移植既有 Python 管线的必要阶段直接用 `ort`。MNN 是 C++ 推理运行时，`mnn-rs` 提供 Rust 绑定，
可当同模型 A/B 候选，先过模型转换、动态宽度、算子和 Windows/macOS/Linux 包验证。RTen 作为纯 Rust
体积对照。medium、tiny 或其他模型档位只有在指定语料有稳定收益后再进入候选。
[oar-ocr PP-OCRv6 预设](https://github.com/GreatV/oar-ocr#ocr-pipeline) · [ort](https://github.com/pykeio/ort) · [MNN](https://github.com/alibaba/MNN) · [mnn-rs](https://github.com/wapznw/mnn-rs) · [RTen](https://github.com/robertknight/rten)

识别用一次有界像素输入，保留现有一件执行、两件排队。试图减少 RGBA→PNG→解码的额外转换时，记录真实
进程和内存开销。共用图像身份、模型版本与源像素坐标，四点框用于选中，行按栏分组，再按段布局译文。
优先测字体实际可用宽度、高度和换行，取代单纯按字符数判断覆盖条件。测试服务逐段验收，正式网络请求仅
提交用户明确选择的文字。现有 OpenAI-compatible 服务要求凭据。免 key 的自托管/公开接口按实际可用性与
授权作为可选服务。旧增强权重的来源和再分发单独纳入模型清单。 [OCR 并发合同](../../../crates/clippy-vision/src/runtime.rs) · [翻译服务枚举](../../../crates/clippy-translate/src/types.rs)

## 模块的职责

```mermaid
flowchart LR
    P["clippy-platform · 平台句柄、权限与帧"] --> C["clippy-capture · 像素坐标、编辑和拼接"]
    P --> M["clippy-media · 录制时间线和回放"]
    C --> M
    C --> V["clippy-vision · OCR 和扫码"]
    V --> T["clippy-translate · 用户提交的文本"]
    C --> S["clippy-storage · 历史和修订"]
    M --> U["Slint · 操作、反馈和窗口"]
    S --> U
    V --> U
    T --> U
```

帧与选区由采集层确定来源、拓扑代次、逻辑/物理变换、stride、格式、色彩和时间。快照只读，持续帧由每次
操作的会话持有，以当前图或下一帧的用途限定数据流。Slint 消费模型和反馈。存储线程只持有 SQLite 请求，
图片编码和 ZIP 组装与写入通过后台工作完成。归档导出在 SQLite 工作线程生成一致性快照，再由单独线程执行
`write_new_archive`。录屏首帧预览前会校验文件，可对长录屏采用绑定产物身份的私有缩略图缓存，
保留播放和导出的完整验证。 [存储工作线程](../../../crates/clippy-storage/src/service.rs) · [归档导出](../../../apps/slint/src/app/settings.rs#L528) · [首帧校验](../../../crates/clippy-media/src/recording/mux/webm_remux.rs#L248)

## 串行实施顺序

| 阶段 | 可直接开始的工作 | 阶段验收 |
| --- | --- | --- |
| 0 基线及包合同 | 固定 `9db24d4` 的合成数据、系统/显示器配置、旧 v5 和现有原生 Release。复用现有门禁和桌面脚本。提前在沙盒安装环境验证旧 updater 的期望资产和签名格式，列出所需平台。 | 数据、二进制 hash 和日志可复现。首次托盘、普通截图和设备权限基线单独可查。 |
| 1 剪贴板和快速截图 | 分两个小提交收敛剪贴板授权/焦点状态和快速冻结/提交。先实际跑通 GNOME Wayland、X11、Windows、macOS。补原生入口识别与可见反馈。 | Unicode、HTML、透明图外部入库再复制。焦点切换及授权拒绝时保留复制。v5 同条件 P95 持平或改善。已知图片选区复制与 PNG 解码像素一致。 |
| 2 采集会话与 renderer | 在平台层先迁 WGC 池、ScreenCaptureKit 和标准 Portal 读帧。沿用现有窗口后台。集中测 FemtoVG/Skia，并固定混合 DPI、旋转、热插拔及窗口速选的像素合同。 | 先取首帧再显示覆盖层。一条连续源可重复提供 ROI。静止时有符合合同的帧，断流/取消可回收。确定 renderer 和安装兼容范围。 |
| 3 自动长截图 | 从 X11 测试页面跑通自动步进，复用共享长图 session。随后迁 Windows/macOS 原生输入、Wayland 同源授权输入与流。接直接复制、保存、贴图。 | 四方向、固定页眉、低纹理、到页尾、撤销和切换目标。每次只建立一条源会话，输入取消后没有延迟事件，输出与拼接金图一致。 |
| 4 录屏与回放 | 用阶段 2 的帧源替换重复抓图，补窗口排除、音轨设备和按需播放器。在可播放的本地产物上先原型比选，固定一个播放器后端。 | 无声和实际可用音轨录制、暂停、继续、强杀恢复、导出、正常回放、seek、关闭释放。每平台至少一份 30 分钟有声证据与音画漂移记录。 |
| 5 离线 OCR 和图片翻译 | 固定 PP-OCRv6 small 的参照输入，首个包验证无需用户安装 Python。用 `StructuredOcr` 接三处入口和同一段落框。用本地服务验证首次与多段译文。 | CER、框 Hmean、阅读顺序和空白 F1 按现有语料判定。模型缺失、取消、切图和敏感项覆盖。三平台冷/热延迟、峰值、退出回落。高 DPI、旋转下译文与对应段落对齐。 |
| 6 日常操作、UI 和输出 | 根据矩阵补齐旧入口。内联高频标注与查看器复用编辑模型，贴图位置/层级按平台处理，补语言、原生文件选择、快捷键动态保存和数据管理。将 ZIP 组装与写入移出 SQLite 回调。 | 复用现有双主题对照与 X11 自动测试。新入口用真实动作验收。归档的图像修订可重新编辑，大小图和长视频均能释放。 |
| 7 从 QA 到正式更新 | 固定候选 SHA，生成四架构 QA 和对应正式安装器草稿。完成实机升级、签名、还原、依赖和进程树检查，再确定是否需要末代 v0.1.x 更新桥。按实际签名及安装结果发布。 | 同一 SHA 的 Linux/Windows/macOS CI、各安装包、人工 QA、五次 PSS 与备份回滚均有证据。旧版稳定更新入口保持正确版本路线。 |

每个候选使用固定输入记录原始问题、替代方案、收益和回退点。连续两次候选无指标或测试推进时记录阻塞，
先继续其他独立任务。涉及 macOS 最低版本、既有性能与数据约束的变更，先出提案再实施。

### 阶段 2 · Ubuntu 22.04 渲染器对照包

**Goal** 在 Ubuntu 22.04 生成可比较的 QA 安装包，确认 Skia 软件渲染能进入发行候选。

**Requirements** Linux QA 工作流显式开启对照时，在一个 Release 二进制中编入 FemtoVG 和 Skia Software，
分别选择对应的 Winit renderer。固定上游 Skia 归档与摘要，QA 包附带许可，元数据列出两个可选 renderer。

**Acceptance Criteria** 两个 renderer 在同一个二进制上完成当前 X11 桌面回归。从 deb 和 AppImage 核对
启动依赖、包内许可和 OCR。记录同机开关窗后内存和截图表现，实体桌面与正式发布验收继续按原门槛执行。

**Out of Scope** 正式渲染器切换、跨平台默认配置、系统最低版本和发布性能门槛。

### 阶段 2 · Linux 正式包采用 Skia 软件渲染

**Goal** 降低 Linux 的窗口与回放退回托盘后的内存占用，保持现有截图速度、字体和透明像素。

**Requirements** Linux x64 正式包与默认 QA 包使用同一套 Skia 软件渲染构建特性，保留原生录屏和回放。
对照 QA 仍可额外编入 FemtoVG。两个 Linux 打包入口共用上游归档校验和许可提取，正式包的构建信息和 QA 归档的
元数据记录实际渲染器。

**Acceptance Criteria** 核对正式构建的渲染器依赖、deb 与 AppImage 随包许可及链接库。不设置 `SLINT_BACKEND`
运行 X11 桌面回归，复验 GNOME 截图与播放关窗回收。发布仍按五次真实桌面空闲 PSS 和实体多屏门槛验收。

**Out of Scope** Windows 和 macOS 的渲染器选型、旧版 Tauri 和安装器最低系统版本。

### 阶段 2 · GNOME 持续采集选区

**Goal** 让长截图与录屏的单次 Mutter 会话直接接收 1× 屏幕上的选区像素，减少每帧从 PipeWire 读回的字节。

**Requirements** 选区按冻结帧的像素尺寸计算，传入 Mutter 前加上屏幕逻辑原点。逻辑尺寸与冻结物理尺寸
不同时沿用全屏流里的源像素裁切。实际流的尺寸须与会话预期一致，避免在几何变化后接入错位画面。

**Acceptance Criteria** 在隔离 GNOME 4K 用相同输入对照区域输出，检查选区输出像素、同会话连续读取、
静止画面、区域外变化和回收。单测覆盖负原点、反向框选、缩放输出的裁切方式。普通截图运行既有像素回归。

**Out of Scope** 分数缩放直接取局部流、非 GNOME Portal 和其他平台原生持续采集另按阶段 2 验收。

#### 阶段 2 · GNOME Shell 菜单的快照交接

**Goal** 在 GNOME 的日历、快速设置、应用托盘菜单和概览中仍能用配置的快捷键截图。

**Requirements** 复用已启用的 Clippy 扩展，由 Shell 接管截图键并沿用 v5 的 Mutter/PipeWire 帧源。
扩展通过现有令牌鉴权。交接只暂停本应用原有的 GSettings 截图条目，注册失败、停用扩展和应用退出时恢复条目。
扩展交付一个场景编号，应用冻结成功后才能通知扩展关闭同一弹窗或概览，再显示选区。桌面普通截图直接走原生
入口。窗口速选保留已有 v5 接口，菜单截图能力独立发现。

**Acceptance Criteria** 在隔离 GNOME 同时运行真实 MediaKeys 和扩展，覆盖实际按键、改键、同键冲突、
设置写入失败、启停与应用退出。每次按键只产生一次截图，菜单开启态可导出像素，失败时不关闭菜单。
正式包复测真实应用托盘和多屏，并按原 v5 性能合同做 1080p/4K 对照。

**Out of Scope** 锁屏截图、整舞台 PNG 预冻结、自定义快捷键默认值。

### 阶段 2 · Windows WGC 持续采集

**Goal** Windows 长截图和区域录屏在同一任务内复用一个 WGC 会话，每次读取只从 GPU 拷贝冻结选区。

**Requirements** 用冻结帧的源像素确定显示器与选区。每个任务持有自己的 D3D11 设备和帧池，空闲时只保留
最新的原生帧，停止时先释放待取帧再关闭会话。静止画面可重复交付已校验帧，显示器关闭或帧尺寸变化时报告
错误。Slint 会话沿用请求隐藏光标的约定，旧版 `VideoRecorder` 保留其包含光标的合同。

**Acceptance Criteria** 离线验证新帧覆盖、关闭唤醒、尺寸拒绝和待取帧释放，交叉检查 Windows 调用链。
Windows 真机需分别验证框选输出像素、静止帧、暂停继续、录制时另截一张图、显示器模式变化与关闭后重开，
并记录从申请到首帧及持续读取延迟。

**Out of Scope** Windows 快速截图的单帧路径、采集时间戳到录屏时钟的映射、音轨和 macOS 持续采集。

### 阶段 2 · macOS ScreenCaptureKit 持续采集

**Goal** macOS 长截图和区域录屏在同一任务内复用一个选区流，把读回与颜色转换推迟到应用请求帧时。

**Requirements** macOS 12.3 起按需加载 ScreenCaptureKit，屏幕录制权限错误通过原有流程报告。
11–12.2 继续使用已有 CoreGraphics 路径，正式包最低版本保持 11.0。在冻结图的源像素上确定选区，
以显示器本地逻辑点设定流的源范围，输出保持选区原始像素宽高。只保留最新画面，静止时允许复用。
首帧、启动与停止等待有上限，显示器变更、流结束或像素不匹配时报告错误。QA 和正式包都提供屏幕录制用途说明。

**Acceptance Criteria** 自动测试覆盖 Retina 与非整数比例投影、BGRA 行尾填充、静止、失败和待取帧释放。
检查两个 macOS 架构及 Linux 完整门禁。Mac 真机用最小版本和较新系统验证包启动、拒绝/授予权限、
Retina 与旋转的源像素、静止和连续帧、切换显示模式和退出重开，并记录首帧与持续读取延迟。

**Out of Scope** 单次快速截图的后端选型、录屏控制窗排除、音轨、帧时间戳和自动滚动。

### 阶段 2 · 非 GNOME Wayland 持续采集

**Goal** 使用已有冻结截图框选的 Wayland 桌面，在长截图与区域录屏期间复用一条 ScreenCast Portal
授权的显示器流，只将选区像素转换为应用帧。

**Requirements** 任务通过系统选择一台显示器。选中的流必须符合冻结屏幕的逻辑位置和尺寸，并在 PipeWire
协商后验证原始像素尺寸。单屏允许 Portal 缺少几何字段，多屏须能唯一匹配。授权和关闭使用任务自己的
D-Bus 连接，取消与拒绝不启动采集，关停释放 Portal 会话。Portal 缺失、没有显示器源，或输出需要
转换方向时沿用现有 Wayland 连续抓图。静止时复用最近的合规画面，断流和尺寸变化不得交付旧帧。

**Acceptance Criteria** 用独立 Sway、xdg-desktop-portal-wlr 和 PipeWire 验证同一次授权的首帧、多个
ROI、静止帧、拒绝、任务取消和重新打开。拒绝错屏并检查有填充的共享内存行，跑 GNOME 原生取帧及
Linux 完整门禁回归。

**Out of Scope** 无法提供冻结帧的合成器需要独立实现单次截图入口。自动滚动、DMA-BUF GPU 读回、
持久授权、录屏控制窗排除和多屏合成留在后续任务。

### 阶段 2 · 非 GNOME Wayland 首帧框选

**Goal** 快捷键、托盘及延时截图在缺少直接冻结协议的 Wayland 桌面也能进入框选，长截图和录屏
接着使用同一个系统授权。

**Requirements** 根据 Wayland registry 判断现有直接协议是否可用。缺少协议时通过 ScreenCast Portal
选择一台输出，核对显示器身份、逻辑范围及协商的原始尺寸，完成首帧后再显示覆盖层。
框选期间归还后续缓冲，暂停像素转换。快速启停实测会使部分 wlr 后端断流，因此保持已授权连接可用。
取消、复制、保存或进入编辑器时释放会话；持续采集在覆盖层关闭后清除待处理的旧帧，
等待选区首帧后只转换选区。保留 GNOME v5 和支持直接协议的桌面原有快路径。

**Acceptance Criteria** 在原生 KDE 或隔离的无直接冻结协议会话，用同一场景验证首帧像素、
剪贴板、框选保存、取消，以及一次授权后连续追加和录制。验证 Portal 拒绝后重新截图、快速交接、错屏和
分辨率变化时的会话关闭行为。继续跑保有直接协议的 Sway、GNOME 和完整 X11 门禁。

KDE 的首帧验收要求选区与未打开选屏器时的底图逐像素一致。若首帧仍含选屏窗，比较 Portal 返回时间、
PipeWire 帧头和输出像素，确认最早可用帧；静止画面和选择器取消均需保持有界等待。

KDE 在连接首帧流前读取 KWin 的窗口关闭特效状态，并维持既有的授权时间戳检查。默认动画、
双倍动画和无动画分别检查同一块横跨系统选屏器边缘的 PNG。选择器取消应释放会话。

**Out of Scope** 旋转流及 DMA-BUF 格式需另做像素验证。整屏批量直存、多显示器合成及授权记忆
沿用各自现有计划。

#### 阶段 2 · 框选后的持续帧时序

**Goal** 使同一授权流交付给录屏的第一帧反映框选层消失后的真实桌面，长截图使用同样的选区交接规则。

**Requirements** 先对照窗口关闭、PipeWire 帧头和输出像素确定时钟与采集边界。只在能够验证时序的
交接中使用源时间戳过滤旧帧，继续在复用会话中转换选区像素。窗口、流或缓冲不合规时沿用有界等待和错误反馈。

Portal 框选确认后先提交透明帧，等待 Wayland 的帧回调推进后再销毁覆盖层。确认超时需要结束
这次交接，释放所持授权流。按现有时序检查录屏和长截图的首帧，覆盖不同的窗口动画速度。

**Acceptance Criteria** 覆盖层显示时更新底层测试窗口，从框选启动录屏后逐像素核对解码第 0 帧。
同一夹具复测静止桌面、快速确认、取消与普通抓图，确认每次只授权一次。继续执行底层显示契约、直接 Sway、
GNOME 与 Linux 完整门禁。

**Out of Scope** 录屏媒体的时间基、音画同步和录屏控制窗排除继续在阶段 4 验收。

### 阶段 3 · X11 自动长截图

**Goal** 从长截图控制窗选一个方向，自动滚动已框选的应用窗口，直至到达边界、用户停止或目标变化。

**Requirements** 原生输入绑定选区中心对应的 X11 窗口。首次输入前定位鼠标，每次发送单个滚轮步进前核对
目标窗口和指针。输入结束时只有指针仍在原锚点才复位。用户移动指针或目标被覆盖后停止后续输入，保留已拼接
结果。复用同一个选区读取器和 `LongshotSession`。根据选区出现的新像素和稳定状态推进，停在无新增区域或
拼接质量无法确认的位置。自动执行期间要能停止，同时保持截取区域不含控制窗。

X11 控制窗隐藏后由窗口服务器确认已撤下，再开始发输入。运行期间可通过移动指针或托盘停止；主动撤销会
阻止迟到的滚轮和还原指针。选区单步观察仍以 500 毫秒为上限，提交前沿用现有拼接质量和预算，核对结果方向。

**Acceptance Criteria** 用确定性滚动页验证上下左右、固定页眉、页尾停止、撤销和取消。对照长图的实际
尺寸及 PNG 像素，核对停止、指针移开和另一窗口覆盖后没有新滚轮事件。低纹理或位移不明确时保留已有长图。
在同一次任务中核对只打开一个采集源，确认手动追加、完成编辑、复制、保存和贴图仍可使用。

**Out of Scope** Windows、macOS 和 Wayland 的输入授权在 X11 行为通过后接入同一控制器。拼接评分和
图像预算继续使用现有合同。

### 阶段 3 · Windows 和 macOS 自动滚动输入

**Goal** 让 Windows 和 macOS 共用现有自动长截图控制器、稳定帧判断、停止许可和输出动作，并保持各自原生的
目标窗口和指针坐标合同。

**Requirements** Windows 从当前采集显示器的物理原点和选区像素计算锚点，复核顶层窗口、进程完整性和
前台目标后发送滚轮。macOS 用 CGDisplayBounds 的逻辑尺寸将冻结选区转换为全局点，按窗口顺序及 PID
核对目标，并在输入前核对系统辅助功能权限。控制窗隐藏确认使用各平台的原生窗口标识。保留单步截止时间、
停用后撤销输入、用户接管时保留指针、权限不足时保留手动追加的合同。

同型号屏幕可使用同一显示器名称，读取器和滚动后端同时匹配冻结时的原点。长截图控制窗隐藏后只请求一次
目标激活，在共享截止时间内等前台切换。运行中前台变化会结束本轮输入。macOS 在发滚轮和提交帧时核对
窗口队列，等画面稳定期间只检查指针和前台，减少反复枚举窗口。

**Acceptance Criteria** Windows 10/11 验证负原点和混合 DPI，macOS 验证 Retina、辅助功能拒绝与恢复。
四向输出、页尾、切换前台目标、移动指针、托盘停止和退出均需用真实窗口复测。平台交叉编译只验编译路径。

**Out of Scope** Wayland 的输入授权和显示器绑定继续按现有 RemoteDesktop/ScreenCast 规格接入。
 [Windows 和 macOS 原生输入合同](../specs/2026-09-22-longshot-native-auto-scroll.md)

### 阶段 3 · Wayland 同源授权与自动滚动

**Goal** 在原生 Wayland 的长截图控制窗中授权单屏画面和指针滚动，继续使用公用拼接与输出。

**Requirements** 先探测两种 Portal 的实际能力，由用户显式打开授权界面。传入当前控制窗的
xdg-foreign parent，不保存恢复令牌。释放旧读取器后才启动组合会话，绑定正确显示器和冻结像素。控制窗
撤下后以新帧重新核对已提交的画面，每次滚动前都核对同一选区，指针坐标和单个离散步进由后端计算。
拒绝、选错屏、目标变化或授权关闭时保留画布，可继续手动追加，必要时由再次点击追加发起单独的画面授权。

**Acceptance Criteria** 隔离 GNOME 对实际 Portal 验证单一组合授权、页尾停止、逐像素输出、拒绝、
取消与目标变化。Sway 无 RemoteDesktop 时保留手动追加。端到端核对授权生命周期、无迟到输入和可复制或
保存的画布，并记录 KDE、多屏、混合 DPI 与实体 Wayland 环境的待验边界。

**Out of Scope** 键盘授权、持久授予远程控制、普通截图入口的授权行为，以及变更现有拼接阈值。
沿用 [Wayland 长截图规格 `PX-LS-WAYLAND-AUTO-01`](../specs/2026-09-23-longshot-wayland-auto-scroll.md)。

### 阶段 4 · 录屏帧时钟与库内播放

**Goal** 让区域录屏沿用原生采集时刻和会话时钟，并在 Slint 录屏库中播放、定位及关闭媒体。

**Requirements** 把源时间和像素一并送过已有取帧边界。先核对 PipeWire 屏幕帧的单调时间，按现有会话时钟
校准，随后接 WGC 和 ScreenCaptureKit 原生源。继续使用原有同步截图采样时钟。暂停后恢复时过滤旧帧，
静止画面、采集前沿和分段封尾共同验证。先用同一批 WebM 对照 GStreamer 和复用现有 VP9/Opus 的候选，
再根据干净安装、首帧、定位、同步、资源和插件闭包决定播放器。 [共享会话时钟](../specs/2026-09-22-recording-shared-clock.md)

**Acceptance Criteria** 在画面切换的已知源上对照源时间、输出时间与首帧像素，验证缓存帧、静止、
暂停、继续、停止和带音轨的长时录屏。分别播放最终文件、独立分段和恢复合并产物，核对定位、结束回调
及关闭后的资源回收，并在干净的三平台安装中复测。

**Out of Scope** 更换 WebM、编码格式与既有音画同步门槛。真实设备和四架构发布包继续按阶段验收。

#### 阶段 4 · 原生视频帧和静止分段

**Goal** 把 PipeWire 视频源的有效 PTS 送到共享录屏时钟，静止时继续写入可独立恢复的 VP9 分段。

**Requirements** 原生时间与 Rust 单调时钟一次校准。同步抓取和缺少原生 PTS 的帧保留取帧观测时刻。
继续使用同一读取器输出最新画面，静止时只交付已确认的采集时间下界，由已有 CFR 编码器重复之前的画面。
已推进的下界和继续录制边界之前的迟到帧丢弃。真实帧、下界和停止保持入队顺序，沿用现有三帧、PCM 和包预算。

**Acceptance Criteria** 固定画面跨过至少一个分段周期后，在停止前取得可解码分段。更新画面并暂停/继续，核对
源时间、输出时序和颜色，复测 Sway 授权框选后的第一帧和隔离 GNOME 的区域录屏。X11 现有回归继续通过。

**Out of Scope** Windows WGC 和 macOS ScreenCaptureKit 的时钟适配随后接入同一帧约定。媒体容器与音频设备合同保持。

#### 阶段 4 · Windows 和 macOS 原生帧时钟

**Goal** 将 WGC 和 ScreenCaptureKit 的区域帧时间送入同一录屏时钟，复用静止推进和续录边界。

**Requirements** 在启动持续源前分别校准 QPC 与 Core Media 主机时钟。WGC 取 `SystemRelativeTime`，
ScreenCaptureKit 取 `SCStreamFrameInfoDisplayTime`。原生时间缺失或超出本地有效区间时采用回调观测值。
录屏只取新帧，长截图仍能读最近画面。保留 macOS 11.0 部署目标和较旧系统的 CoreGraphics 读帧。
[WGC 视频帧时间](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.direct3d11captureframe.systemrelativetime)
· [ScreenCaptureKit 帧信息](https://developer.apple.com/documentation/screencapturekit/scstreamframeinfo/displaytime)
· [Core Media 主机时钟](https://developer.apple.com/documentation/coremedia/cmclockgethosttimeclock%28%29)

**Acceptance Criteria** 检查 QPC 和 Core Media 单位换算、时间范围及现有 Linux 门禁，验证 Windows Slint
入口和两个 macOS 架构的平台层。目标系统补静止分段、恢复前旧像素拒绝、原生时钟和真实有声音画对照。

**Out of Scope** 音源选择、录制浮窗排除与播放器保持本阶段的独立验收。

#### 阶段 4 · Linux 和 Windows 录屏设备选择

**Goal** 录屏库能为下一次录制选择明确的 PipeWire 系统输出、WASAPI 回环输出或麦克风设备。

**Requirements** 复用平台设备枚举，打开录屏库或手动刷新时只启动一次后台查询。按设备身份保持选择，
同时保留无声与跟随系统默认。显示名有长度上限，同名项可区分，原生 ID 留在 Rust 状态。
显式设备启动前消失或录制中断开时报告错误，不自动切换到另一设备。录制开始时固定本次选择。
[录屏设备约定](../specs/2026-09-23-recording-audio-devices.md)

**Acceptance Criteria** 设备刷新、同名、过期选择、默认项和禁用音频构建通过测试。用隔离 PipeWire
验证明确目标进入实际会话，目标缺失时不会录到默认音源，并在 Windows 继续实机核对。

**Out of Scope** macOS 音源、双源混音、跨重启偏好、热切换及听感和长时漂移验收另行实施。

#### 阶段 4 · Slint macOS 系统声

**Goal** 在 macOS 13 起可选系统声，同既有区域录像一起编码为可恢复的 VP9/Opus WebM。

**Requirements** 只在明确选择系统声后打开音频，使用冻结时选定的显示器。复用动态 ScreenCaptureKit、采集时钟
和共享音频 worker。独立音频输出不请求第二份视频画面，暂停关闭音频流，恢复丢弃上一段缓存，正常停止提交已到达
的尾部。系统声请求 48 kHz 双声道并排除 Clippy 自身声音。将原生 PCM PTS 通过流同步时钟转到视频使用的主机时钟，
回调交付有界 PCM。保留 macOS 11.0 最低部署目标。
[Apple 音频采集](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/capturesaudio) ·
[Apple 流同步时钟](https://developer.apple.com/documentation/screencapturekit/scstream/synchronizationclock)

**Acceptance Criteria** 系统声选项遵循实际 13.0 运行时能力。验证交错和分平面 PCM、队列上限、起录及恢复时刻、
停止尾部和 100 毫秒拆分合同。同一 SHA 三平台门禁，macOS 13+ 实机核对权限、自产声音排除、静音、暂停恢复与长时漂移。

**Out of Scope** 本次接线只覆盖系统声。麦克风、混音和浮窗排除仍由本阶段后续验收。

#### 阶段 4 · 共享 macOS 麦克风重采样

**Goal** 把已验证的麦克风 PCM 校验和重采样迁到共享媒体层，供 Slint 的 ScreenCaptureKit 麦克风输出复用。

**Requirements** 复用固定的 Rubato 5.0.0 带限 sinc。保持原有 8–192 kHz、mono/stereo Float32 PCM、48 kHz
双声道输出、100 毫秒拆块和正常停录封尾。保留旧版 QA 的 feature 入口和依赖、许可合同。Slint 后续接线继续用
系统声已接入的原生主机 PTS，按设备能力显示麦克风。
[既有重采样合同](../specs/2026-09-23-recording-macos-resampler.md) ·
[Apple 麦克风输出示例](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos)

**Acceptance Criteria** 迁移后在共享层执行现有 13 项格式、时间线、滤波和封尾测试，并核对供应链锁定。
默认新版构建继续只依赖实际使用的媒体能力。

**Out of Scope** 抽离阶段保留现有用户入口。macOS 15 权限、设备选择、双源混音和长录作为后续接线与实机验收项。

#### 阶段 4 · Slint macOS 麦克风

**Goal** macOS 15 起在录屏库选择默认或指定麦克风，通过 ScreenCaptureKit 独立音频输出写入现有 VP9/Opus WebM。

**Requirements** 后台枚举只读设备目录。确认录制后、创建录屏会话前请求麦克风权限，等待中可取消。捕获开始时
固定实际麦克风，录制中设备断开即结束，已提交分段可恢复。继续保留 macOS 13/14 系统声和正式包 11.0 部署目标。
核对流配置 selector，打包用途说明、主应用的 Audio Input entitlement 与重采样许可。共用主机时钟、八包队列与 Rubato 合同。以原生 PTS 的相对采样位置
判定连续性，以换算后的主机时间锚定新连续段。停录封尾，暂停丢弃滤波状态与旧缓冲。
[麦克风权限](https://developer.apple.com/documentation/avfoundation/requesting-authorization-to-capture-and-save-media) ·
[设备 ID](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/microphonecapturedeviceid) ·
[Audio Input entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input) ·
[重采样合同](../specs/2026-09-23-recording-macos-resampler.md)

**Acceptance Criteria** 验证运行时音源选项、设备目录刷新、录制前权限和取消、Core Media 原生 PCM 格式、非整数
包时长的连续性、实际时间空洞、重叠、暂停、继续与停止尾部。原生 CI 执行平台测试。Intel 和 Apple Silicon 实机覆盖
内建/外接设备、不同原生采样率、权限拒绝后重试、设备消失、暂停恢复、短录音和 30 分钟音画时钟。

**Out of Scope** 双源混音、旧系统麦克风、持久化设备偏好与录制中切换设备。

#### 阶段 4 · Slint 录屏双源混音

**Goal** 录屏库可为下一次录制同时选择系统声和麦克风，生成一条可随视频分段恢复的 Opus 音轨。

**Requirements** 两个原生源由同一音频工作线程和会话时钟持有，复用共享混音、暂停、继续和停录合同。沿用
48 kHz 双声道、固定 0.5 增益、100 毫秒迟到判定与一秒队列上限。已进入重采样器的真实 PCM 阻止对应区间
被确认成静音。原生包预算内无后续数据时提交已采集的滤波尾部。系统输出和麦克风按各自目录固定，已移除的
显式选择会拦截启动。macOS 15 起显示混音，系统声音使用已有默认路径。
[共享混音合同](../specs/2026-09-23-recording-audio-mix.md) · [设备选择合同](../specs/2026-09-23-recording-audio-devices.md)

**Acceptance Criteria** 重放 8 kHz 分包，验证首次输出、静音与有声转换、较晚输入、暂停与尾部。用两路可区分
信号解码成品，检查固定增益、单音轨、时长与分段。验证录屏库选择、独立设备刷新和失效状态。真实设备的权限、
断开、暂停、恢复和 30 分钟音画同步按平台验收。

**Out of Scope** 录制中热切换、每路可调增益、降噪、跨重启设备偏好和容器变更。

#### 阶段 4 · Windows 录屏控制浮窗

**Goal** Windows 可在录制中通过浮窗暂停、恢复和停止。录制画面保留浮窗所在位置的原始像素。

**Requirements** 复用共享物理矩形和 Slint 浮窗生命周期。Windows 10 2004 前仅在选区外有安全位置时显示，
并在原生摆位或缩放变化后检查边界。2004 起先创建隐藏浮窗，等待原生窗口就绪，由当前应用的 HWND 设置
`WDA_EXCLUDEFROMCAPTURE`。原生排除成功后创建 WGC 会话，会话就绪后显示浮窗。排除失败时从托盘操作。
[Windows 捕获排除合同](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)

**Acceptance Criteria** 核对旧版 Windows 的几何策略、原生排除的系统门槛和应用启动路径。用真实 Windows
10/11 验证全屏、边角选区和混合 DPI，在浮窗下放可识别的参考图，解码录制首帧和暂停恢复后的帧。
验证排除失败时仍能从托盘控制录制。记录 Windows 原生 CI 与实际像素证据。

**Out of Scope** 本次接线保持录屏格式及共享时间线。macOS 和 Wayland 的浮窗范围按各平台能力单独验收。

#### 阶段 4 · macOS 录屏控制浮窗

**Goal** macOS 12.3 起在区域录制中用浮窗暂停、继续和停止，并在录屏中保留浮窗下的原始画面。

**Requirements** 按选定显示器的逻辑点摆放隐藏浮窗，等待 Winit 创建真实窗口。主线程读取本次 NSWindow 的编号，
采集线程在同一份 ScreenCaptureKit 枚举里唯一匹配显示器、窗口编号及本进程归属，在首帧前构造精确排除过滤器。
窗口目标丢失或重复时由现有会话启动回滚处理。照常按共享时钟和源像素采集。成功启动且窗口身份一致后才显示浮窗。
准备或启动期间停止时，浮窗不映射。macOS 11 至 12.2 的录屏由托盘控制。
[既有精确窗口排除规格](../specs/2026-09-21-recording-macos-screencapturekit.md) ·
[Apple ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos)

**Acceptance Criteria** 复现后端异步创建原生窗口，并验证隐藏窗口可取得稳定身份。核对缺失、重复、异进程窗口
以及启动取消。用 macOS 原生安装包验证同一录制里的暂停、继续、停止、提前关窗，覆盖 Retina 与混合 DPI 屏幕，
解码比较浮窗所在区域和显示前后的像素。macOS 双架构交叉检查和同一提交的原生 CI 分开记录。

**Out of Scope** 捕获排除只涉及录屏浮窗。Wayland 浮窗按合成器能力单独验收。

#### 阶段 4 · GStreamer 库内播放候选

**Goal** 在录屏库验证原件、独立分段和恢复文件的原生嵌入播放、暂停、定位和关闭。

**Requirements** 以可选构建特性接入 `playbin`、单帧 `appsink` 和系统音频输出。点击播放后在媒体线程校验本地产物并启动解码；窗口只取最新画面和播放状态。VP9 沿用录制使用的 BT.709 色彩矩阵。重复定位合并为最新请求，回到列表、关闭窗口和开始录像时停止播放并释放管线。

**Acceptance Criteria** 在录屏库中用三份对照文件核对首帧、暂停后定位的画面和声音、结束反馈及关闭后的音频流回收。运行候选和默认构建的本地检查。按同一判据评估复用现有 VP9/Opus 的候选，并核对三平台安装包的运行库和插件。

**Out of Scope** 正式播放器选型、改写既有录屏格式和原生音频采集时钟。

#### 阶段 4 · 轻量 WebM 播放候选

**Goal** 复用现有 VP9 和 Opus 解码器，按录屏文件自己的索引定位，并为录屏库提供逐帧视频和系统音频输出。

**Requirements** 沿用录屏清单校验，选中一个产物后在同一文件句柄完成哈希和后续读取。通过 `SeekHead` 读取 `Cues`，定位时只解码选中关键帧和随后需要的帧；音频从预读边界之前开始解码，按采样序号裁掉 pre-skip、定位前的 PCM 和尾填充。复用现有纳秒时间基、BT.709 映射、大小上限和录屏库控件。保持视频待取帧和音频输出有界。

**Acceptance Criteria** 用同一批原件、独立分段和恢复文件核对向前及向后定位、首帧像素、PCM 数量和结束边界。索引指向受限文件内的真实 cluster，尾部定位与回退可复测。接入系统音频后，在同一桌面对比两种候选的首帧、定位、长时同步、关闭释放和运行依赖。

**Out of Scope** 通用 Matroska 导入、录屏格式改写、正式播放器切换和采集时间戳合同变更。

#### 阶段 4 · 轻量候选的库内播放

**Goal** 在 Linux QA 构建中从录屏库播放轻量 VP9/Opus 候选，用与 GStreamer 相同的入口和样本验证。

**Requirements** 在媒体线程解码并以八个 Opus 包的容量保存待播 PCM。系统回调和解码线程单向交换立体声样本，画面按已提交的采样序号和设备预测的播放延迟推进。暂停、重定位和关窗时释放本次音频流，继续播放从相应位置重新预读。沿用原有录屏库控件、有界画面交付和产物校验。系统默认输出是日常入口，QA 可显式指定隔离设备。

**Acceptance Criteria** 用有声原件、独立分段和恢复文件验证首帧、暂停、正反定位、继续、播放结束和取消。实际监听系统输出，验证暂停和关窗后旧流回收。另跑无声录像、设备缺失、队列上限和时钟边界。用同源码的两个 QA 构建记录延迟、PSS 和动态库，再验证跨平台及长时同步。

**Out of Scope** 正式播放器切换、macOS 部署目标变更、音频采集时间戳变更。

#### 阶段 4 · Linux QA 安装包原生回放

**Goal** 用 Linux deb 和 AppImage 验证录屏库自带的 VP9/Opus 播放器。

**Requirements** Linux QA 测试和出包使用同一个原生回放特性。沿用 CPAL 的 PulseAudio 协议输出，
兼容 PipeWire-Pulse。deb 声明 CPAL 链接的 ALSA 库，包的记录写明 `recording_playback=pulseaudio`。

**Acceptance Criteria** QA 工作流确认打包的二进制链接到预期的 ALSA 库。从两种包启动录屏库，
核对有声原件、分段和恢复件的首帧、声音、定位与关窗释放。Ubuntu 22.04 真实安装单独记录。

**Out of Scope** 正式包默认播放后端、录制音源和时间戳合同。

#### 阶段 4 · Windows 轻量播放器候选

**Goal** Windows 的录屏库能播放自有 VP9/Opus 录像，并用系统默认输出播放声音。

**Requirements** `recording-playback-native-qa` 在 Windows 启用已有的 WebM 解码器、PCM 队列和录屏库控件。通过
CPAL 的 WASAPI 共享模式打开播放流，沿用 48 kHz 双声道与现有队列上限，由系统完成流级格式转换。保留 QA 对
指定设备的选择。暂停、定位和关窗时按现有生命周期释放播放流。Windows 的 QA 安装包启用该特性并记录来源。

**Acceptance Criteria** 验证 Windows 含此特性的 Slint 入口和共享媒体层。用同一批无声和有声原件、分段、恢复件
检查首帧、正反定位、暂停和关窗。记录系统默认输出的可听样本、播放结束和流回收。Windows 原生安装验收单独记录。

**Out of Scope** 正式包默认播放器切换、采集和录制格式改动、macOS 音频设备适配。

#### 阶段 4 · macOS 轻量播放器候选

**Goal** 在 macOS Intel 和 Apple Silicon 的 Slint QA 包中播放自有 VP9/Opus 录屏。

**Requirements** 沿用现有索引解码、八个 Opus 包的 PCM 队列、录屏库控件和取消流程。macOS 通过 Core Audio
的 `DefaultOutput` AudioUnit 连接系统默认输出。在 AudioUnit 的客户端总线协商 48 kHz 双声道 Float32，
由系统管理物理设备格式和缓冲。固定版 CPAL 的 macOS 路径会尝试设置硬件物理格式和设备缓冲大小，因此
这里直接使用默认输出 AudioUnit。用回调的有效 host time 和当前主机时钟估算播放位置，时间无效时报告错误。
暂停、定位和关窗都释放当前 AudioUnit。QA 构建记录 `recording_playback=coreaudio`。
[Apple 默认输出 AudioUnit](https://developer.apple.com/library/archive/documentation/MusicAudio/Conceptual/CoreAudioOverview/SystemAudioUnits/SystemAudioUnits.html) ·
[CPAL 0.18.2 输出路径](https://github.com/RustAudio/cpal/blob/e1612d5d98152f8dc2a62e1b51ef7cbf4f7f26b7/src/host/coreaudio/macos/device.rs#L819)

**Acceptance Criteria** 双架构 QA 使用同一特性测试和打包。用无声及有声原件、独立分段、恢复件验证首帧、
暂停、定位、播放结束和关窗回收。在 44.1 和 48 kHz 设备上记录可听输出、音画时差，并核对设备的采样率和
缓冲设置。交叉检查、原生 CI、干净安装与设备测试单独记录。

**Out of Scope** 正式包播放器切换、手动选择 macOS 输出设备、录制时钟、编解码格式、最低系统版本。

- Linux 主机用同一 Core Audio 适配源、锁定的依赖和 11.0 部署目标执行严格 Clippy，两种 Darwin 架构通过。
  此范围覆盖适配代码与系统 API 类型。Windows GNU 的完整媒体层也通过该播放特性的严格交叉检查。
- 隔离 Linux QA 复测系统默认输出。有声原件、独立分段和恢复件均验证了画面、定位后的正弦频率、播放结束及
  关闭后的音频流回收。无声录像在设备不可用时仍能播放和定位。有声录像指定失效设备时显示错误。
  Mac 出包与 44.1/48 kHz 实际设备继续验收。
- 记录见 `target/test-artifacts/slint-stage4-coreaudio-adapter.8AwBEO/` 下的双架构日志，
  以及 `target/test-artifacts/slint-stage4-macos-player-regression.REisck/linux-native-library.log`。
- 本地完整门禁首轮在共享测试二进制的链接阶段遇到构建盘空间不足，10 项通过、1 项失败。移动旧的可重建
  增量缓存后，核对同一源码，再次运行完整门禁得到 11 项通过、0 失败、0 跳过。日志位于同目录的
  `ci-local.log` 和 `ci-local-posix-retry.log`。

#### 阶段 4 · 正式安装包原生回放

**Goal** 让正式 Slint 录屏库无需 `ffplay`，原生播放当前的 VP9 WebM 和旧版留下的 MJPEG AVI。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 正式与 QA 包共用已对照的有界播放器，保留原件、已提交分段、暂停、正反定位、结束和关窗回收。
WebM 继续使用现有 VP9/Opus 路径。AVI 沿用 Clippy 写出的 RIFF 和 `idx1`，在同一个已校验的文件句柄按帧读取，
单次只解码当前 JPEG。两者共用录屏库的播放时钟和控制。Linux deb 声明 `libpulse0`，AppImage 携带所需的 libpulse，
安装包元数据记录 PulseAudio、WASAPI 或 Core Audio 后端。

**Acceptance Criteria** 以真实录屏写入器生成 AVI 原件和中断分段，验证两种条目、正反定位、帧内容、取消与拒绝受损数据。
用正式入口的构建验证有声 WebM、恢复件和旧 AVI，检查关闭后线程和设备输出释放。Linux 核对两种安装包的依赖和运行，
Windows/macOS 实装与实体设备长时音画同步继续按最终验收执行。

**Out of Scope** 通用 AVI 导入、录制音频时间戳、文本朗读、签名策略和格式切换。

#### 阶段 4 · 文本朗读原生输出

**Goal** 让干净安装的 Slint 使用系统默认设备朗读选中文字，并在关闭文本工具时停止播放。

**Requirements** 保留现有有道端点、敏感文字拦截、字数与响应上限。Slint 直接消费 MP3 字节，用 Symphonia
的 MP3 特性逐包解码。朗读和录屏共用有界 PCM 队列以及 PulseAudio、WASAPI、Core Audio 输出。朗读按
源采样率提交双声道 PCM，由系统完成设备采样率转换。取音、解码和播放由现有工作线程负责，关窗沿用取消令牌。
安装包包含解码器许可及对应源码出处。 [Symphonia MP3 接口](https://docs.rs/symphonia-bundle-mp3/0.6.1/symphonia_bundle_mp3/)

**Acceptance Criteria** 使用 24 kHz 单声道和 44.1 kHz 双声道 MP3 核对声道、音调和结束状态。损坏响应显示
错误，再次朗读可恢复。以干净 `PATH` 验证播完及播放中关闭，确认音频流及时移除，录屏回放继续通过原有回归。
Windows 和 macOS 的正式包分别验证默认输出和关窗。n+
**Out of Scope** 服务商与端点切换、离线语音合成、朗读语言选择和录屏时间线调整。

#### 阶段 5 · 按需离线识别进程

**Goal** 让 Slint 的全尺寸识字窗和历史预览共用可运行的 PP-OCRv6 small 候选，进程退出后归还模型内存。

**Requirements** 在明确配置资源目录的 QA 构建中按需启动独立 worker。Rust/ORT 依赖与主应用分开构建，固定 det、rec 和字典的摘要。按源图尺寸和已有 32 Mi 像素上限直传 RGBA，复用单次执行、两项排队、相同输入合并和 60 秒识别预算。连续请求复用模型，停用 10 秒后回收进程。关闭窗口或切换预览只取消相应消费者，最后一个消费者离开时先回收子进程再释放执行许可。返回真实四点框、行文字和行置信度。

**Acceptance Criteria** 从真实 Slint 入口验证源图坐标、复制和两张不同图片连续识别，核对子进程 PID 复用及退出。复现运行中取消、模型缺失、失效资源、空闲退出和应用退出。记录进程树热态 PSS 与回落，重复实际识别后检查队列预算。使用固定模型和语料继续验证布局与翻译。

**Out of Scope** 此步保留逐行选择能力。段落归组、多栏与旋转质量、正式安装包的资源分发与默认引擎选择继续按阶段 5 验收。

#### 阶段 5 · 文字方向、空格和阅读顺序

**Goal** 提高离线识别的旋转、英文空格和多栏阅读质量，维持源图选框以及资源按需释放。

**Requirements** 固定 PP-OCRv6 small 的检测模型、通用识别模型、字典和线程参数。用同一个图像管线比较候选，保留
原图四点框与已批准的方向分数、像素、行数和并发边界。英文空格候选只能补匹配位置的空白，保留通用模型的非空白字符
和已有空白。按画面布局分清阅读顺序与段落，行仍可单独选择、复制和翻译。

**Acceptance Criteria** 仓库四向语料的四行文字全部正确，源框均在原图内并命中真值。同机使用其余固定语料核对空白
F1、非空白 CER、多栏顺序、耗时及进程峰值。单图空白补全不能更改标点或符号。段落通过跨列、跨行与独立块夹具，
并验证点击、翻译及源图映射。

**Out of Scope** 本步保持平台安装包和模型分发合同的既有要求。公式结构、其他模型档位和复杂背景去除不加入本步。

#### 阶段 5 · 随包离线识别资源

**Goal** 新安装的 Slint 包从自身资源目录启动 OCR，不需要设置 bundle 环境变量或安装 Python。

**Requirements** 把模型、字典、worker、匹配的 CPU 运行库和许可放入同一版本的安装包。用摘要固定公开资产，在
干净构建环境生成 worker。按每个安装器的资源目录定位文件，保留按需启动、关闭回收和已批准的最低系统版本。

**Acceptance Criteria** 检查包内路径、运行库架构、实际系统 ABI、资产摘要和许可证。在 Linux x64、Windows x64、
macOS Intel 和 Apple Silicon 的干净安装上验证冷启动不加载 OCR，打开图像后可离线返回行框和段落，关闭后回收。
Linux 增加 deb 与 AppImage 资源加载对照，macOS 核对 worker 和运行库的签名及最低部署目标。

**Out of Scope** 正式 updater 签名切换和旧版更新桥仍在阶段 7 验收。

macOS 源码包从可访问的 ROCm 公共镜像拉取微软发行记录固定的 Git 对象。提交摘要、ONNX 子模块、
CPU 构建、两种架构和 11.0 部署目标继续按本阶段的要求验收。

### 阶段 6 · 截图标注撤销与重做

**Goal** 在冻结截图覆盖层恢复标注撤销与重做。用户可留在选区内反复修改，再复制、保存或进入编辑器。

**Requirements** 每个选区保留完成的标注和可重做的标注。添加新标注会截断重做记录，清空或更换选区时同时
释放两份记录。保留现有标注数与像素预算，复制、保存和进入编辑器继续使用同一套源坐标与共享编辑模型。

**Acceptance Criteria** 在隔离桌面点工具栏撤销和重做，用 Ctrl+Z、Ctrl+Shift+Z 和 Ctrl+Y 验证快捷键。
macOS 核对 Cmd 组合键。检查撤销后新增标注无法恢复旧记录，重做后的标注在选区可见，剪贴板、PNG 和编辑器
输出像素一致，进入编辑器后仍可编辑。

**Out of Scope** 此步处理当前内联标注的历史。画笔、文字、马赛克及窗口速选继续按阶段 6 补齐。

#### 阶段 6 · 截图内联画笔、文字与马赛克

**Goal** 框选后留在截图覆盖层完成画笔、单行文字和区域马赛克，再沿用复制、保存或进入编辑器的操作。

**Requirements** 自由画笔记录源选区坐标，沿用编辑器的采样上限。文字先点击定位再输入，Enter 确认，Esc
返回选区，复制和保存可确认当前输入。三种工具进入同一份标注历史并复用共享编辑格式。马赛克使用共有的源像素
网格和预乘平均，拖拽时只画边框，松开后在工作线程生成小图。每个选区同时只处理一次预览，从冻结缓冲读原像素。

**Acceptance Criteria** 用真实鼠标画折线、输入文字、拖出马赛克，检查三者的位置和撤销、重做、取消。校验
马赛克预览与输出的格子颜色和边缘采样，剪贴板、PNG 与重新打开的编辑器输出像素一致。已有截图、长图及录屏
入口继续通过 Linux 完整门禁，并记录 4K 马赛克的编辑响应。

**Out of Scope** 接下来的独立步骤处理窗口速选及其混合 DPI 验收。

#### 阶段 6 · 冻结截图窗口速选

**Goal** 截图时悬停显示光标下的最上层窗口，单击锁定该窗口在当前显示器上的区域，再用现有操作复制、
保存、标注、长截图或录屏。

**Requirements** 冻结帧先交付覆盖层，后台读取当前窗口快照。X11 使用窗口管理器堆叠和可见边框，
GNOME Wayland 读取已启用的 Clippy Shell 扩展，Windows 使用 DWM 可见矩形，macOS 使用同一批
Core Graphics 窗口字典。用每块冻结帧自身的坐标变换裁剪窗口交集。点击时锁定当时的候选和源像素边界，
拖拽仍走自由框选，空白处单击选择该显示器。窗口列表只属于发起它的覆盖层。

**Acceptance Criteria** 自动测试覆盖负原点、两块不同缩放的输出、遮挡顺序和精确源像素边界。隔离桌面
验证重叠窗口、空白点击、手动拖拽以及取消重开。GNOME 使用真实扩展载荷核对位置。Windows/macOS 在
各自的混合 DPI 实机继续验收；缺少窗口坐标能力的 Wayland 会话可继续自由框选。

**Out of Scope** 跨屏合成、Shell 扩展安装入口及最终发布矩阵按各自步骤验收。

#### 阶段 6 · 跨屏框选与静态图像合成

**Goal** 从一块显示器拖到另一块时，在各屏同时看到同一个桌面选区。松开后可以复制、存 PNG，
或把合成图送入现有图片编辑器。

**Requirements** 继续显示各自冻结帧。拖拽按起点覆盖层的坐标变换同步到冻结时的桌面布局，只传选区矩形。
每屏预览裁在自己的可见范围，工具栏放在松手所在的屏上。取证时分别检查 X11 和 Windows 的物理桌面坐标，
以及 GNOME、其他直接采集 Wayland 和 macOS 的逻辑桌面坐标。Wayland 沿用按下时由合成器建立的指针抓取。
[Wayland 输入与坐标合同](https://wayland.freedesktop.org/docs/book/Protocol.html#input)

确认后才在后台分配选区画布。统一像素密度取参与合成屏幕中的最大值，每块输出映射到同一个像素网格，
低密度区域按最近邻采样，屏幕间空隙透明。密度相同且像素对齐时直接复制行。继续遵循现有截图及编辑器
的像素预算。跨屏工具栏提供复制、保存、编辑和取消；回到单屏后仍可用单屏标注、长截图和录屏。

**Acceptance Criteria** 单测覆盖负原点、混合密度、旋转后的画面尺寸、布局空隙、正反方向和超预算。
在双屏桌面验证按住鼠标跨屏预览、松开后点第二屏工具栏、回到单屏、取消重开。复制和 PNG 用已知底图
逐像素校验，编辑器的画布应显示同一合成结果。记录隔离桌面以及 Windows/macOS 原生实机各自的验收结果。

**Out of Scope** 跨屏长截图和跨屏录屏仍需要各自的多源持续采集设计。单输出 Portal 授权按其选择器范围处理，
多输出授权属于单独的会话合同。显示器热插拔和目标系统的混合 DPI 继续纳入平台验收。

#### 阶段 6 · GNOME 窗口速选扩展管理

**Goal** GNOME Wayland 用户能从 Screenshot 设置安装和启用内嵌扩展，查看何时可以窗口速选，并可停用或移除
当前用户安装的 Clippy 扩展。

**Requirements** 继续使用仓库唯一的 v5 扩展及原有 UUID。安装按用户目录交付离线文件，已有私有令牌直接沿用。
首次安装时保留其他扩展的启用设置，登记当前 UUID 并说明下次登录生效。GNOME 已识别的扩展通过 Shell 启用或
停用。安装、升级和移除只在用户点击后执行。较新协议、其他路径管理的扩展和不受支持的 Shell 版本显示各自状态。
窗口速选与设置页使用同一个已鉴权的窗口列表调用。状态读取和写入在设置页按需执行。
[GNOME 扩展启停实现](https://github.com/GNOME/gnome-shell/blob/50.1/js/ui/extensionSystem.js) ·
[用户级扩展目录](https://teams.pages.gitlab.gnome.org/Websites/help.gnome.org/system-admin-guide/extensions.html)

**Acceptance Criteria** 在隔离的真实 GNOME Wayland D-Bus 会话，从空目录经设置安装，检查文件、权限和列出的
UUID。重启隔离 Shell 后，从设置看到可用并实际悬停、选择及保存窗口。停用、再次启用和移除均走实际按钮。
单测覆盖未知文件保留、只修改目标 UUID、沿用旧令牌和识别更高版本。多平台构建和普通截图继续通过现有门禁。

**Out of Scope** 系统 UI 的冻结和全局截图快捷键依旧按 v5 采集计划单独验收。扩展的贴图摆位能力按贴图任务接入。

#### 阶段 6 · 保存后立即应用全局快捷键

**Goal** 用户保存剪贴板、贴图和截图快捷键后，当场使用新按键。保存失败时仍可用原来的按键。

**Requirements** X11、Windows 和 macOS 继续使用已有的原生管理器。在提交新配置前先尝试新增按键，保留仍被任一
动作使用的注册。平台注册或配置原子写入失败时撤销本次改动，设置保留旧配置，允许用户修正草稿重试。GNOME
Wayland 在原 v5 路径上更新自己的 GSettings 条目并保留其他条目。其余 Wayland 由现有 Global Shortcuts Portal
会话管理实体键位，按会话版本接入桌面的配置入口和状态。
[Global Shortcuts Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html)

GNOME 在原有快捷键线程中处理本次保存，先核对可枚举的系统和自定义快捷键。互换时保留原物理键并更新动作命令，
普通改键由媒体键服务监听 GSettings 变更。写入失败时恢复本次改动的条目，配置及其他写入在当前保存结束后继续。
Shell 内直接注册的键没有公开枚举或逐键确认接口，物理按键触发仍以真实桌面回归为准。
[GNOME 变更处理](https://github.com/GNOME/gnome-settings-daemon/blob/50.0/plugins/media-keys/gsd-media-keys-manager.c#L773-L805) ·
[Shell 注册接口](https://github.com/GNOME/gnome-shell/blob/50.1/js/ui/shellDBus.js#L186-L214)

非 GNOME Wayland 的设置显示 Portal 回报的实际键位和未分配状态。Portal 2 使用当前会话打开系统快捷键设置，
Portal 1 提示从桌面设置修改。配置页响应同一会话的键位变更，保存主题、截图路径等设置时保留已有的首选键位。
验收覆盖取消授权、识别版本、配置当前会话、更新分配和关闭会话。
[Portal 版本与变更通知](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html)

**Acceptance Criteria** 录制和手填都使用同一保存流程。验证不重启即可触发新按键，旧按键停止触发，并支持两个
动作交换按键。同一应用的重复按键、其他应用占用、写入失败均保留旧配置及可用按键。修复输入后可直接重试。
用隔离 X11 和 GNOME 实测，Windows/macOS 与非 GNOME Portal 在对应原生桌面验收。

**Out of Scope** 新增全局动作、改变快捷键默认值及替换 v5 截图入口。

#### 阶段 6 · 设置原生文件选择

**Goal** 从设置用系统选择器打开截图目录、OCR 清单和备份。支持没有可用选择器的桌面继续手填路径。

**Requirements** Linux 使用 XDG FileChooser Portal，Windows 和 macOS 使用原生面板。只在用户发起操作时
启动选择，不新增 GTK 或 WebView 运行依赖。目录和清单回填当前草稿，仍由截图设置的保存按钮提交。归档使用
原有 `.clippy.zip` 导入导出合同和禁止覆盖规则。取消时保留草稿，关闭设置后忽略旧窗口的选择结果。

**Acceptance Criteria** 从设置实际选择目录和 JSON 文件，核对保存前后配置及截图落盘位置。导出后再导入
同一份 ZIP，核对数据。测试取消、关窗后迟到响应、重复请求、未安装 Portal 和同名文件。Linux 用真实 Portal
验证，Windows 和 macOS 另做原生窗口及打包验收。

**Out of Scope** 录屏导出选择器、归档格式和系统持久文件授权机制。

#### 阶段 6 · 归档写入与剪贴板入库

**Goal** 大备份写入期间，剪贴板仍能入库并读取历史。

**Requirements** SQLite 工作线程只取一次归档快照，交给按需启动的单个写入线程。归档格式、敏感项保护、
摘要校验和原子禁止覆盖规则照旧。正常退出等待已发起的归档结束。失败由原设置入口反馈并允许重试。

**Acceptance Criteria** 在隔离桌面暂停归档写入，另一个应用复制新文本。在恢复写入前核对新文本已进入
SQLite，恢复后核对 ZIP 可读且仍由原快照生成。验证已存在目标文件保留、失败后重试和正常退出等待收尾。

**Out of Scope** 调整持久化格式、替换 ZIP 实现或降低同步落盘要求。

#### 阶段 6 · 设置 OCR 状态与诊断

**Goal** 在截图设置看到已保存配置选择的 OCR 引擎、缺失或损坏的资源，以及该如何恢复。

**Requirements** 进入截图页、保存和手动重查时按需检测。结果与识别时的引擎选择一致，区分停用、内置
PP-OCRv6、增强清单、Tesseract 及不可用。内置模型复用 worker 的清单和有界摘要校验。检查在后台执行，
最多一个正在运行的请求和一个最新请求。取消或关闭设置不提交配置，旧窗口的结果不能更新新窗口。检查不加载
推理运行时、不启动 worker 或 Python。判断系统 Tesseract 时复用现有的有界版本探测。

**Acceptance Criteria** 用实际打包布局验证内置模型、缺失及坏摘要。测试增强配置成功、增强配置失效时的
Tesseract 状态、停用及清除自定义路径后恢复内置引擎。真实设置窗口验证重新检查、保存前后及快速关窗重开，
并观察哈希校验不启动识别进程。重建独立 OCR worker，并以真实模型复测识别输出。

**Out of Scope** 从系统安装 OCR 工具、替换模型或改变识别和降级策略。

#### 阶段 6 · 界面语言

**Goal** 新版可跟随系统语言，也可显式选择简体中文或英文，接续旧版用户的语言设置。

**Requirements** 复用 `AppConfig.language` 的 `auto`、`zh-CN` 和 `en`。启动按保存值选择语言，点击保存后
当场更新原生界面和托盘，保存失败时保留当前语言。静态界面用 Slint 自带的编译翻译，Rust 生成的界面文本
共用同一词表。剪贴板内容、快捷键、路径、翻译语言代码与屏幕来源等数据按原含义处理。

**Acceptance Criteria** 真实桌面验证中文系统跟随、显式英文优先、简体中文切换与重启恢复。在设置页核对
失败保存与重试。检查托盘、剪贴板和操作面板、截图标注、贴图、录屏、OCR 和文本工具的主要入口、键盘操作、
中文字体及布局。记录 Linux 实际窗口和 Windows/macOS 检查的范围。

**Out of Scope** 翻译后端的源/目标语言设置、系统自身提供的对话框与第三方诊断文本。

#### 阶段 6 · 设置清理剪贴板历史

**Goal** 从 Slint 设置的数据与备份入口清理非收藏历史，便于管理积累的本地数据。

**Requirements** 在执行前明确显示删除范围并等待二次确认。取消、切页和关闭应丢弃确认。复用现有 SQLite
事务、收藏保护、全文索引重建和关联译文清理。作业由存储线程处理，成功后刷新历史和统计。

**Acceptance Criteria** 在隔离数据目录先取消后确认，核对普通记录、收藏、保存的贴图、关联译文、全文索引、
运行中设置窗口和系统剪贴板。失败时使用已有事务回滚并显示错误。

**Out of Scope** 清空收藏、删除贴图或录屏、修改历史上限与人工清理的策略。

#### 阶段 6 · 图片扫码结果

**Goal** 从截图、图片查看器和贴图扫码时，能在多条结果中定位和复制指定的一条。

**Requirements** Slint 保留共享解码器返回的格式、正文、源像素定位点和结果上限状态。点击定位点或列表项选择
同一条结果。单项复制和全部复制仅发送原始文本。没有定位点的结果仍可从列表使用。截图覆盖层的直接扫码需允许
失败后保留选区，选区变化或关闭时丢弃旧任务结果。[平台扫码验收](../../native-qa.md#3-所有平台的公共场景)
截图扫码读取与静态导出一致的冻结选区和已完成标注。跨屏选区按合成像素中心回投各输出，结果在覆盖层内呈现，
原有复制、落盘与编辑入口仍能使用。

**Acceptance Criteria** 用同一张二维码与条码的混合图，通过实际界面核对多条结果与格式、原图选点、逐项和
全部复制。覆盖 100% 和 125% 缩放、跨两屏以及无结果后继续复制截图。验证改选区和关闭覆盖层会废弃正在识别
的任务，原有 OCR 段落选择流程继续通过回归。

**Out of Scope** 新码制、扫码历史、自动打开链接和网络请求。

#### 阶段 6 · 查看器可编辑保存与重开

**Goal** 从 Slint 查看器保存图片的可编辑修订，重启后由落盘 PNG 或剪贴板历史恢复原图和标注。

**Requirements** 保留普通 PNG 导出。显式保存可编辑副本时，登记共享 SQLite 根图与修订，再用原子写入和系统
剪贴板提交同一份合成像素。输出文件和剪贴板只有扁平 PNG。使用现有 PNG 编码、哈希、renderer v2 和相同的
SQLite 查询，不改变文件命名、数据库或归档格式。文件发布失败时给出错误，文件已保存但复制失败时显示对应状态。
内存模式只提供现有的普通 PNG 导出。
应用通过系统选取文件或 Winit 支持的本地文件拖入打开图片。输入按现有 PNG 尺寸和字节预算读取，一次只处理一个
导入。扁平文件只有精确匹配合成像素的本机修订才恢复标注。旧版 iTXt v2/v3 用共享解析器读取，renderer v2
保留原图和操作，renderer v1 延续旧版以合成图为新根图的迁移行为。

**Acceptance Criteria** 在隔离桌面从查看器绘制并保存，比较文件和剪贴板的解码像素，核对 SQLite 修订和 PNG
均符合现有合同。重启后通过拖入或原生文件选择重开，从历史再次贴图，验证恢复和撤销标注，并记录源图及输出摘要。
另验证一个像素改动、重复文件名、文件保存失败、取消选择，以及旧版 iTXt v2/v3 的导入和另存为 SQLite 修订。
跟踪各目标系统的原生拖入能力，Wayland 至少验证同一导入路径的系统文件选择器。

**Out of Scope** 新工程文件格式、在 PNG 中写回原图、迁移 renderer v1 标注坐标以及修改 Winit。

#### 阶段 6 · 原生表格预览

**Goal** 剪贴板 HTML 侧栏和 Markdown 工具在 Slint 中按原文顺序显示文字、表头和表格。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 共用带文字和表格的文档模型。在现有后台预览任务中解析，进入界面后构建 Slint 模型。Markdown
保留列对齐，HTML 支持表头和列合并。宽表可横向滚动，单元格内容可选择和复制，普通段落和原文复制入口保留。
沿用 128 KiB 解析上限，控制非虚拟化表格最多 1,024 个单元格和 32 列，超出时提供已有纯文本内容。
外部资源、脚本和网页样式继续按原生预览合同处理。

**Acceptance Criteria** 解析测试覆盖段落与表格顺序、Unicode、列对齐、列合并和输入上限。在隔离 X11
从历史和工具实际查看表格，验证窄栏宽表滚动、单元格复制、旧的纯文本复制和敏感预览。运行完整本地门禁。

**Out of Scope** HTML 跨行合并、嵌套表格、链接打开、代码语法高亮、媒体预览。

#### 阶段 6 · 原生代码预览

**Goal** 让剪贴板历史和 Markdown 工具用 Slint 显示可选中的代码和语法颜色。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** Markdown 围栏按明确的语言标记选择语法。历史纯文本可识别 JSON、shebang、明确的 Rust、
Python、JavaScript 和 TypeScript 声明，并支持带围栏的 Markdown。其余普通文字保留原有预览。
代码使用与主题匹配的颜色和等宽字体，选中内容保留 Unicode、缩进、制表符和换行。Markdown 与历史复用
现有后台工作和文档模型。语法仅按需加载，整份预览继续以 128 KiB 为上限，超长行和未知语言可使用原生
无高亮代码视图。链接和 Markdown 控制字符在代码中按字面显示，历史敏感项仍在解析前拒绝。

**Acceptance Criteria** 验证有语言标记的围栏、未识别语言、JSON、可确认的普通剪贴板代码、长行和纯文本。
在隔离 X11 的浅色和深色主题下核对实际颜色、选择后复制和原始复制。低开销验证解析器首次装载、显示
代码后关闭窗口及常驻内存。运行完整 Linux 本地门禁。其他平台使用同 SHA 安装包复测。

**Out of Scope** 推断所有无语言信息的混合文本、执行代码、从剪贴板内容加载语法文件、网页 CSS 和远程资源。

#### 阶段 6 · 连续输入时的历史搜索

**Goal** 快速修改历史搜索词时，存储线程短暂繁忙也能显示最后一次查询的结果。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 首次查询立即提交。保留一个在途历史查询，期间的输入合并为最新一次刷新；旧结果和旧错误
不更新窗口。共享队列暂满时在窗口可见期间重试。关闭窗口后停止重试，重新打开读取当前筛选。保持数据库
写入队列容量和提交顺序。

**Acceptance Criteria** 在隔离 X11 用真实 SQLite 写锁暂缓贴图工作区的分组写入，连续输入超过队列容量的
搜索词。释放写锁后，分组写入成功，最终搜索只显示对应的代码并可打开预览。关闭面板后仍可继续操作工作区。

**Out of Scope** 修改 SQLite 搜索排名、剪贴板存储容量或界面设计。

### 阶段 7 · macOS Intel 冷构建时限

**Goal** 让 Intel 安装包在无原生构建缓存时完成随包离线 OCR 的编译、烟测和签名校验。

**Requirements** Intel 的 QA 和正式出包各留 120 分钟，其他架构沿用现有时限。继续使用固定的 ONNX Runtime
源码、原生架构、现有部署目标与验收命令。作业由测试标签或正式流程按各自已有规则触发。

**Acceptance Criteria** 检查两套工作流的矩阵及版本分流。在 GitHub Intel runner 实际生成 QA DMG、验证
OCR worker 和动态库架构与最低版本，并保留构建及烟测日志。正式包验证仍按发行门禁执行。

**Out of Scope** 更换 ORT 版本、裁减算子、关闭测试、放宽部署目标和改变签名策略。

#### 阶段 7 · macOS Intel QA 的离线 OCR 准备

**Goal** 让冷构建的 Intel QA 出包能取得已在原生系统验收的离线 OCR，需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** Intel 先在原生 runner 准备 OCR worker、固定版 ONNX Runtime、模型和许可，并执行现有校验。
安装包作业等同一次工作流的 OCR 准备通过，再核对源码 SHA、归档摘要和资源清单。继续执行宿主测试、
DMG 的架构和签名校验，以及装包后的 OCR 烟测。Intel 两个作业各保留 120 分钟时限，Apple Silicon、Linux
和 Windows 的 QA 启动不依赖 Intel。

**Acceptance Criteria** 验证工作流分支、同 SHA 归档和错误摘要拦截。冷构建取得 Intel DMG，核对 QA
包内 worker 的 12.3 上限、ORT 库的 11.0 上限及签名、烟测。记录两个作业耗时和同一 SHA 的发布验证状态。

**Out of Scope** 修改正式发布工作流、ORT 版本、算子集合、最低部署版本或签名策略。

#### 阶段 7 · macOS Intel QA 的 checkout 固定提交

**Goal** 修正 Intel OCR 准备作业的 checkout 固定提交，进入原生 OCR 冷构建。

**Requirements** Intel OCR 准备和 macOS Slint QA 出包使用同一个已验证的完整 checkout 提交。
保留对应架构的构建、OCR 归档、签名与烟测。

**Acceptance Criteria** 回归测试拒绝截断的 checkout 提交。GitHub 的 Intel 准备作业完成初始化并进入编译，
再验证后续 DMG 的签名与 OCR 烟测。

**Out of Scope** 正式发布流程、Linux 和 Windows QA、构建时限及安装包合同。

#### 阶段 7 · 正式草稿的旧客户端更新产物

**Goal** 让 Slint 的正式发布草稿备齐 v0.1.21 客户端可识别的更新清单和签名资产。

**Requirements** Linux 复用最终 AppImage，Windows 复用完成 Authenticode 签名的 NSIS；macOS 将签名过的
`Clippy.app` 归档为 `.app.tar.gz`，核验解包后的代码签名。更新文件名沿用现有四平台清单合同，签名由固定的
`cargo-packager signer` 使用现有更新密钥生成。写草稿前核对同一 tag、源码 SHA、包身份、文件摘要及旧客户端
信任公钥。全部验证通过后，使用现有清单生成器附上 `latest.json` 和四份签名。正式草稿保留既有发布审批方式。
新建草稿和重跑时按解析后的 SemVer 显式标注预发布，避免 RC 公布后成为旧客户端 `releases/latest` 的更新来源。

**Acceptance Criteria** 用实际 v0.1.21 已发布文件和公钥验证现有格式，用一次性密钥给 Slint AppImage 签名并
按旧版验签库验证。草稿流程以合成四平台清单覆盖正确产物、错误 SHA、文件改动、签名不匹配。原生阶段分别记录
macOS 归档、Windows NSIS 和 Linux AppImage 的签名与产物来源，原地更新结果按正式候选另行验收。
用稳定 tag 和 RC tag 分别测试建草稿、重跑和遇到已发布版本时的行为。

**Out of Scope** 公开发布、改变稳定渠道、换密钥、新版客户端更新界面、改变 Authenticode 或公证策略。

#### 阶段 7 · Linux deb 桌面入口连续性

**Goal** 从稳定版 v0.1.21 覆盖安装后，原有桌面快捷方式和收藏仍能启动 Clippy。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** Slint 正式 deb 提供原有 `com.clippy.app.desktop` 和 `Clippy.desktop`。应用列表只显示一个
Clippy。入口使用已安装的 `clippy-app` 和旧版窗口类。解包后的旧包可按两个 ID 查找，新包基线只可按
`clippy-app.desktop` 查找，且未提供旧窗口类。

**Acceptance Criteria** 用实际 deb 和隔离的桌面数据目录查询三个 ID，核对一个可见入口、启动目标和窗口类。
正式出包检查 deb 内的三个入口文件。

**Out of Scope** AppImage 桌面集成、升级签名和其他平台的桌面入口。

#### 阶段 7 · Slint 原生更新

**Goal** 在正式版设置页检查、下载、验证并安装适合当前安装格式的升级。继续使用现有公开稳定频道，
旧客户端可以消费同一清单。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 复用旧客户端的 GitHub Releases 地址及 Minisign 公钥。仅接受 SemVer 优先级更高的稳定版本，
按当前安装类型选择 AppImage、deb、NSIS、MSI 或对应 macOS 架构的 app 归档。清单保留原四项，Slint
正式草稿另签 deb 和 MSI，使用 Slint 专用清单键，保留旧客户端的选包顺序。下载按块写入私有临时文件并验签，
可信签名注释必须绑定带版本的实际资产文件名。
网络、文件和签名处理在后台执行，手动触发。AppImage 及 macOS app 更新保留回滚副本，包管理器和 Windows
安装器按系统授权机制安装。重启前协调应用退出及录屏、备份等任务。

**Acceptance Criteria** 用真实 v0.1.21 清单复测无降级。用测试密钥和当前发行脚本验证六项资产、签名篡改、
版本或格式调包、取消下载与文件失败。验证设置反映检查、下载、验签、失败重试及安装状态。分别在 AppImage、
deb、NSIS、MSI 和两种 macOS 架构安装一个实际签名的较新候选并重启，覆盖数据保留、失败回滚、权限拒绝与
运行任务。验证稳定清单与预发布、旧版维护 tag 独立。

**Out of Scope** 更换发布服务或信任密钥、自动后台轮询及改变操作系统安装授权。

##### Linux AppImage 下载和原位替换

**Goal** 从正式版设置下载已签名的较新 AppImage，在原路径安装并重启。新版启动失败时恢复原文件并重启旧版。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 核对 AppImage runtime 和实际运行的包内入口，保留挂载或解包启动方式。后台下载可取消，只接受验签后的 AppImage。
在原文件所在目录暂存新文件和旧文件，使用同文件系统原子替换。重启前等待应用退出并释放单实例锁，
有录屏、长截图或归档等任务时留在当前版本。应用完成原生启动并进入事件循环后，由目标版本确认启动。

**Acceptance Criteria** 用隔离的安装包、数据和签名测试较新版本的下载、取消、重启及数据保留。模拟目标进程
提前退出和不确认启动，检查原 AppImage 原路径恢复、可执行权限及旧版重新启动。非 AppImage 入口不显示
AppImage 的安装动作。

**Out of Scope** 本次先验证 AppImage。deb、Windows 和 macOS 安装适配继续按本阶段原验收范围推进。

##### Linux deb 通过系统包管理器更新

**Goal** 正式 deb 安装在设置中下载和验签，通过系统 PackageKit 完成授权安装，再重启 Clippy。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 以 dpkg 登记的 Clippy 可执行文件和安装状态判断当前格式。沿用更新清单的 deb 专用资产和
已有下载状态。提交 PackageKit 前核对 deb 的包名、版本、架构和已安装版本顺序。保留系统权限提示，并在同一
D-Bus 事务中等候安装结果。只在 dpkg 确认目标版本已配置后重启。授权拒绝或安装失败时保留可重试的已验签文件；
安装成功时遇到正在进行的任务，可在任务结束后重启。统一退出流程负责清理应用和释放单实例锁。

**Acceptance Criteria** 用实际 deb 和一次性密钥在隔离 Ubuntu 从设置下载、验签、安装并重启，核对 dpkg 版本、
应用 PID、设置和 SQLite 历史。验证普通独立程序不会选用 deb，错误的软件包身份和过期候选不会进入系统事务。
用非管理员会话覆盖系统拒绝，确认原应用和已验签文件仍可用。用任务夹具验证安装后可以延后重启。

**Out of Scope** 系统 apt 降级和恢复使用已有管理员流程，Windows 与 macOS 按各自格式验收。

##### Windows MSI 沿用正式安装升级系列

**Goal** 从 v0.1.21 的正式 MSI 安装升级到 Slint MSI 时，由 Windows Installer 原位接管原安装。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 正式 MSI 使用旧包的 `UpgradeCode`，保留每机器安装范围、主程序组件标识及文件名。
WiX 完成事务升级时才替换旧版，安装失败由 Windows Installer 回滚。QA 包沿用自己的升级系列。
发布和 QA 对实际生成的 MSI 检查产品属性及正常升级的 `Upgrade` 表行。

**Proposal** 原方案只在清单提供 Slint 专用 MSI 键。v0.1.21 锁定的 Tauri updater 优先读取
`windows-x86_64-msi`，缺少这个键时会取通用的 NSIS 包。Slint 清单补上这个 MSI 键，复用同一份 MSI
和签名，保留通用 NSIS 条目。保留旧 updater 请求的安装后启动，使原 MSI 用户继续按原格式升级。
[旧客户端的取包顺序](https://github.com/tauri-apps/plugins-workspace/blob/11211c30e71796cd737280303244552bb7f70797/plugins/updater/src/updater.rs#L693-L721)

**Acceptance Criteria** 读取官方 v0.1.21 的 MSI 表作为基线。正式候选与其升级系列相同，QA 仍与正式隔离。
核对旧客户端的 MSI 与 NSIS 选包。原生 Windows 使用安装在自定义目录的 v0.1.21 验证覆盖升级、安装后启动、
唯一卸载记录、数据复用和失败后恢复。

**Out of Scope** 本步骤固定安装包身份。应用内下载后的 NSIS/MSI 退出、安装和重启交接继续按本阶段验收。

##### Windows 应用内 NSIS/MSI 安装交接

**Goal** 正式 Windows 版从关于页下载并安装当前格式的签名更新，安装器结束后从原路径重启。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 用 MSI 的安装系列或当前用户 NSIS 注册核对正在运行的程序路径，便携版继续提供检查更新。
按发行脚本的数字版本核对签名包及已登记版本，拦截已由外部升级的候选和错包。更新期间沿用现有任务保护，
正常清理应用后，由临时进程等到原进程退出，再让 Windows Installer 或 NSIS 安装。保留系统授权与取消流程，
安装期间持单实例锁，成功时核对新版本登记；用户取消或安装失败时尽可能从仍登记的旧版本重启。系统要求重启时
提示用户。临时进程独立复验下载签名，安装完毕后回收暂存文件。

**Acceptance Criteria** 用实际安装的 NSIS/MSI 核对自定义目录识别、签名包、应用退出、安装结果和重启。
覆盖未登记程序、篡改、安装格式或版本不符、拒绝或取消、外部已更新、活动任务等待和失败后数据保留。
用同 SHA Windows 原生出包验证系统授权和安装器回滚。

**Out of Scope** 修改 MSI 事务回滚策略、使用更新程序绕过系统授权或强制重启 Windows。

##### macOS 应用内安装与启动回滚

**Goal** 从正式 macOS 版关于页安装当前架构的签名更新。保留既有 `.app` 的路径、用户数据及恢复旧版的能力。
需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 识别实际运行的正式 Slint `.app`，沿用稳定清单选择 Intel 或 Apple Silicon 的归档。下载后在
安装目录同盘的私有目录展开并复验。归档只允许包内路径和普通文件及目录，限制解压体积。核对 `Info.plist`、
签名内的 `BUILD-INFO.json`、主程序架构与 macOS 严格代码签名。运行中的录屏、截图与导出任务继续使用现有保护。
原进程清理应用后原子交换两个应用目录，交接期间协调单实例启动。目标版本在事件循环确认启动后清理旧包。
启动提前退出或超时则原子换回并重启旧版，回滚失败时保留旧包和恢复路径。当前目录拒绝写入时提示用户，
避免修改已安装的包。
[Darwin rename 手册](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/rename.2) ·
[Apple 代码签名验证](https://developer.apple.com/library/archive/technotes/tn2206/)

**Acceptance Criteria** 用 Intel 与 Apple Silicon 的系统签名夹具覆盖带空格路径、原子交换、重启确认、提前退出、
无确认超时、数据保留和失败后的暂存回收。补包身份、架构、版本、篡改、路径越界及安装目录拒写用例。
用同一 SHA 的实际 Slint 安装包复测关于页下载和安装、旧版可恢复、启动后设置与剪贴板历史可用。

**Out of Scope** 改动发布密钥和公证政策，替挂载的 DMG 或只读位置获取管理员权限，以及改变用户数据结构。

## 实施记录

### 阶段 0 · Linux 基线

- 隔离 X11 下，`9db24d4` 的完整 v0.2 本地门禁为 11 项通过。固定的 QA Debug 二进制 SHA-256 为
  `84765efe738a495e44cfcb2fd91b397ccf999382f1a9561674174c7d781de48a`。
  本机 v0.1.21 v5 二进制为 `66dfcd3e13377e0fc4d6e2f4102eafeddc12501b66ba0686be6b377e0cc8e20f`。
- Ubuntu GNOME 50.1、1280×800 虚拟显示器、FemtoVG 默认路径。通过同一个 D-Bus 截图入口采样，首个
  全屏窗口映射作为终点。Slint 单次冷样本 556.2 ms，20 次热态 P50/P95 为 112.2/133.5 ms。
  Tauri v5 同口径为 312.4 ms 和 273.3/281.8 ms。实体按键、首个可框选帧和完整启动另验。
- 在独立 X11 会话用本机 v0.1.21 和 `475c62c` 的生产 deb 解包二进制演练数据升级。通过外部复制入库、
  新版读取、SQLite 完整性检查、配置一致及备份还原。该结果覆盖解包运行与数据迁移。
- 核对旧 updater 的 Linux x64 AppImage、Windows x64 NSIS EXE、macOS 两架构 `.app.tar.gz` 资产命名，
  及四个平台同名加 `.sig` 的签名文件。用一次性密钥为早期 Slint AppImage 生成签名和现有格式
  `latest.json`，通过验签、声明版本变化及单字节篡改测试。生产密钥、客户端实际取包安装和同 SHA 三平台验收待阶段 7。
  [包资产合同](../../../scripts/generate-updater-manifest.mjs) · [数据升级测试](../../../scripts/qa/slint-linux-upgrade.py)

基准日志保存在本地 `target/test-artifacts/slint-migration-closure/`，完整门禁原始报告位于
`target/test-artifacts/slint-full-parity/complete-ci.log`。

### 阶段 1 · Wayland 粘贴授权

- 隔离 GNOME 50.1 复现了拒绝授权、清除、再申请后无对话框。平台粘贴模块改用当前授权工作线程自己的
  D-Bus 连接，已授权会话内的粘贴继续复用该会话。
- 在真实 RemoteDesktop Portal 上复测了拒绝后重新打开对话框、勾选记住后连续两次重启、撤回后拒绝
  自动粘贴、撤回后再次授权。用平台层回归报告记录结果，安装包设置入口、目标应用焦点和完整剪贴板往返仍待验收。
  [Portal 工作线程](../../../crates/clippy-platform/src/paste/portal.rs)

#### 阶段 1 · 无 XWayland 的剪贴板授权与传输

**Goal** 在 Clippy 中接通无 XWayland 的原生剪贴板复制与历史，通过现有的一次显式 Wayland 授权使用系统 Portal。

**Requirements** 当系统剪贴板后端不可用时，在同一个 RemoteDesktop 会话启动前请求 Clipboard，并核对
返回的授权能力。允许用户记住并恢复已授予的能力。用当前 D-Bus 工作线程处理所有者变化和传输，按会话与代次隔离
结果，保留文本和图像字节上限，限制读写 FD 的等待。连续请求同一份数据时逐个回应序号。取消或撤回后立即释放会话
和数据引用。已有可用的剪贴板后端继续处理自己的读写。

**Acceptance Criteria** 在无 XWayland 的 GNOME 上从真实 GTK 窗口复制 Unicode、HTML 和透明 PNG，
由 Clippy 入库并复制回另一窗口。用查看器和截图的实际动作确认像素，连测两次所有者切换及退出释放。验证取消、
撤回、恢复令牌和失效后重新授权。分开验证正常原生后端和拒绝授权时可用的前台复制，延续既有空闲内存门槛。

**Out of Scope** 自动弹出权限、GNOME Shell 扩展代读剪贴板、绕过合成器焦点规则和更改历史存储合同。

隔离 GNOME 50.1 的 registry 交付 `wl_data_device_manager`，本次没有两个 data-control 接口。Clipboard
Portal 在真实键盘授权会话内向原生 GTK 发送了字节一致的 PNG，并从 GTK 读回 Unicode 和透明 PNG。
一个 PNG 的实际传输可收到多个请求序号。读取 FD 需等待数据就绪。勾选记住后，另一个 D-Bus 连接用原授权
令牌恢复了键盘和剪贴板能力，未再出现对话框。
证据位于 `target/test-artifacts/slint-stage1-wayland-clipboard.b4CLMgxm/` 的
`protocols.log` 和 `native-portal-roundtrip.log`。以上为协议探针。
[系统协议](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html)

- Slint 在原生剪贴板后端无法打开时，通过设置页顶部的 Wayland 权限入口请求 Clipboard。现有 Portal 线程持有
  同一会话及当前数据，按代次校验外部读取。管道限制字节数和等待时间，逐个应答请求。自动粘贴开关只控制输入，
  清除权限会关闭会话及删除保存的令牌。GNOME 50 系统对话框在无共享屏幕时要求勾选远程交互才能确认。
  [GNOME 对话框](https://github.com/GNOME/xdg-desktop-portal-gnome/blob/50.0/src/remotedesktopdialog.c#L109-L122)
- 无 XWayland 的隔离 GNOME 50.1 上，真实 GTK4 窗口复制的 Unicode、HTML 及其纯文本、透明 PNG 均经
  Slint 历史复制回 GTK3，文字和 RGBA 一致。查看器连续发布两次同一图像，GTK3 均取得正确像素。
  实际框选及复制的 160×112 截图与 GTK 原生背景逐像素一致。开启自动粘贴后，同一会话将历史文本送入原 GTK3 输入框。
- 系统对话框拒绝后，GTK4 仍可发布剪贴板内容，Clippy 未记录新内容。退出时调用 Portal Close，合成器继续提供已复制的
  截图。记住的授权在重启后从设置恢复时未再弹窗。GNOME 停止共享发出 Closed，应用停止入库。
  在设置清除令牌后，可重新弹窗授权并恢复入库。
- QA 二进制 SHA-256 为 `3b9dce333a8550f9874c2b1d995509d909ac2f2b3928784870c7e8376d0e5e4a`。
  应用记录在 `target/test-artifacts/slint-stage1-portal-clipboard-app.Xi2jl4cN/gnome-final.log`，
  D-Bus 时序在同目录 `clipboard-dbus.log`。完整 Linux 门禁 11 项通过、0 失败、0 跳过，见
  `final-ci/run.log`。平台层通过 Windows GNU 和 macOS 双架构严格交叉 Clippy。
- 同一构建拒绝授权后，Slint 已聚焦的快捷键输入框可通过标准 Wayland 剪贴板复制选中文本，GTK3 读取一致。
  记录为 `foreground-probe-r2.log`。前台操作沿下节接入。

#### 阶段 1 · 纯 Wayland 前台复制

**Goal** 系统授权被拒绝或不可用时，用户从已聚焦的 Clippy 窗口主动复制历史、截图或查看器内容。

**Requirements** 复用 Slint 所在的 Wayland 显示连接，使用本次窗口操作的真实输入序号。后台准备 UTF-8、HTML 或
PNG，提交前重新确认焦点与序号。仅在合成器回报本次选区所有权后反馈成功。关闭截图覆盖层后仍按需交付复制数据。
沿用文本、图像和写入时限。已有原生剪贴板或获准的 Portal 时继续使用现有路径。

**Acceptance Criteria** 在无 XWayland 的隔离 GNOME 拒绝 Portal 后，用 GTK 核对历史 Unicode 与 HTML、透明 PNG、
截图和查看器。测试异步准备期间切换焦点、同一图像重复复制和退出释放。完整本地门禁与原生安装包分开记录。

**Out of Scope** 前台路径的后台监听、输入注入、主动要求授权和修改合成器策略。

隔离 GNOME 使用额外事件队列复用已映射 GTK 窗口的 Wayland 显示连接。文本和透明 PNG 均收到所有者通知；
GTK 在源窗口隐藏后读取 13×11 RGBA 逐字节一致。延后提交期间切走焦点，原文本仍能读到。记录见
`target/test-artifacts/slint-stage1-wayland-foreground.9opuoSIY/core-probe.log`。
[Wayland 选区协议](https://wayland.freedesktop.org/docs/html/apa.html#protocol-spec-wl_data_device)

- Winit 的窗口事件循环处理前台选区，后台准备和按需交付由已有剪贴板线程完成。文本、HTML 和 PNG 与 Portal
  共用同一份格式和大小限制。截图先撤下覆盖层可见内容，等合成器确认所有权后释放原窗口。
- 无 XWayland 的隔离 GNOME 50.1 实测拒绝授权后，用真实按钮和 Ctrl+C 复制历史。Unicode、HTML 及其纯文本、
  透明 PNG 都由 GTK3 等值读回。查看器连续两次发布相同 PNG 都得到确认。合成器确认选区后关闭截图覆盖层，
  GTK3 仍能取得 160×112 的逐像素一致截图。D-Bus 记录中拒绝后没有新增 Portal 剪贴板请求。
- 持有 SQLite 写锁，在查看器操作保存可编辑 PNG 后切换到外部窗口。解锁后文件仍按原像素保存，Clippy 保留了
  外部剪贴板。实体 GNOME/KDE、最终安装包和空闲 PSS 继续验收。
- QA 二进制 SHA-256 为 `ce8eb85a567dcee0fe2dd152853ee78d5ce39f7894cc38699459be5151a263fc`。
  同一构建复测了已授权的历史往返、截图和查看器复制、恢复授权、自动粘贴和撤销权限。完整 Linux 门禁
  11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口通过严格交叉 Clippy，使用关闭默认录屏特性的配置。
  记录见 `target/test-artifacts/slint-stage1-wayland-foreground.9opuoSIY/` 下的 `final-foreground/run.log`、
  `final-foreground/application-wayland.log`、`final-foreground/portal-profile.log`、`final-portal/run.log` 和
  `final-ci/run.log`。

#### 阶段 1 · 剪贴板不可用时的敏感历史清理

**Goal** 在系统剪贴板不可用期间，按原有期限清理未收藏的敏感历史。

**Requirements** 剪贴板读取正常时，先完成当前快照的入库判断，再执行过期清理。打开剪贴板失败时同样检查
清理期限。继续用 SQLite 事务同时清理条目与 FTS，检查周期为 30 秒，敏感条目的保留期为 300 秒。

**Acceptance Criteria** 在没有 XWayland 和剪贴板授权的 GNOME 会话，复现启动时过期条目仍被保留的问题。
修复后验证启动已过期和运行中到期的两条合成历史均从主表与搜索索引清理，收藏和普通历史仍可搜索。
用可用的剪贴板复核当前内容已存在时的去重及过期顺序。

**Out of Scope** 剪贴板授权、复制入口和存储期限的调整。

- 修复前，隔离 GNOME 50.1 禁用 XWayland 且没有剪贴板授权。重启后已过期合成记录仍在主表。
  修复后启动即从主表和 FTS 清理第一条，运行中到期的第二条约 30.1 秒后清理。普通条目与收藏的敏感条目仍可搜索。
- 用同一 QA 二进制在隔离 X11 验证系统剪贴板持有已登记内容时，原记录先完成去重和续期，保留相同 ID、
  敏感标记和唯一 FTS 项。纯 Wayland 前台复制也以真实输入复测了 Unicode、HTML、透明 PNG、失焦和截图。
  QA 二进制 SHA-256 为 `a27bf9062d21f302d0b79c477df4051008e5cfe52133e7603341fc5c427c7bdd`。
- 完整本地门禁 11 通过、0 失败、0 跳过。证据在 `target/test-artifacts/slint-stage1-sensitive-expiry.JniHEJ/`，
  包括 `before-repro/run.log`、`after-wayland/run.log`、`after-x11/run.log`、`after-foreground/run.log`
  和 `ci-local.log`。Windows 和 macOS 继续原生验收。

### 阶段 1 · 剪贴板系统通知

**Goal** 缩短 Windows 和 X11 从用户复制到历史入库的等待，减少没有剪贴板变化时的线程唤醒。

**Requirements** X11 监听现有 XFixes 连接，Windows 注册 `WM_CLIPBOARDUPDATE`。同一个剪贴板线程等待
系统通知、应用请求和过期清理期限。应用请求继续使用容量为三的队列，发送成功与关闭队列时都唤醒线程。
读取前后的代次校验保留，以免把两次复制的不同数据格式入成一条。暂时读取失败时按原 250 毫秒间隔重试，
没有可用通知的会话沿用轮询。所有通知资源随工作线程释放。
[Windows 剪贴板通知](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-addclipboardformatlistener) ·
[Windows 句柄与消息等待](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-msgwaitformultipleobjectsex)

**Acceptance Criteria** 同机隔离 X11 从外部逐次复制至少 20 条不同文本，每条核对 SQLite 内容并记录入库
P50、P95 及 1.25 秒空闲区间的工作线程唤醒。验证外部复制、应用写入和退出会立即唤醒原线程。完整桌面回归
覆盖 Unicode、HTML、透明 PNG、复制粘贴与焦点变化。Windows 用真实系统消息和测试文本验证通知、序列号及
工作线程唤醒，同 SHA 原生检查和真机安装另记。

**Out of Scope** Wayland 授权与新协议、macOS 变更检测方式、历史保留期限和 SQLite 格式。

- 同一隔离 X11 测试各复制 24 条不同 Unicode 文本并查询 SQLite。入库 P50 从 184.6 降至 7.8 毫秒，P95 从
  230.1 降至 8.8 毫秒。1.25 秒空闲内，剪贴板线程的主动上下文切换由 5 次降为 0 次。托盘退出约 28 毫秒。
- Windows GNU 平台层通过严格交叉检查。隔离 Wine 用系统剪贴板复验系统通知、应用请求唤醒及读写内容的三个
  用例，均通过。源码和原始日志见 `target/test-artifacts/slint-stage1-clipboard-notify.EHktz6/`。
  Windows 真机时延和安装包继续按平台门禁验收。
- Windows GNU 的 Slint QA 入口通过交叉检查，macOS 平台层两架构通过严格交叉检查。在同一 X11 夹具中用会话
  标记走轮询路径，24 条均正常入库，P95 为 229.9 毫秒。全局关闭 XFixes 的虚拟服务器无法启动 Winit，
  这条记录保留在 `fallback.log` 和 `app-fallback.log`。轮询对照见 `fallback-session.json`。
- 同一源码在 NTFS 构建目录的 X11 QA 链接阶段重现 `Invalid argument`。将链接输出放到本机 POSIX 临时目录，
  再使用宿主回环服务和隔离桌面复跑 `./scripts/ci-local.sh`，结果为 11 项通过、0 失败、0 跳过。记录见
  `x11-link-native-retry.log`、`x11-link-posix.log` 和 `ci-local-posix-host.log`。

### 阶段 1 · 快速截图缓冲

- Slint 覆盖层保留一个共享源缓冲，提交后裁切线程只读这一份缓冲。复制、落盘、编辑和滚动截图使用同一套
  源像素映射，录屏读取同一选区尺寸。单测验证原采集缓冲释放、Slint 图像与裁切共享源缓冲及 RGBA 像素。
- 在 3840×2160 虚拟 GNOME 用相同点位取样，每组 1 次冷态、20 次热态。将缓冲转换放在采集线程的候选
  得到覆盖层 PSS 中位数 430.2 MiB、热态 P95 329.3 ms，原路径同轮为 376.3 MiB、316.5 ms。
  同轮旧版 v5 热态 P95 为 742.7 ms。保留原 UI 转换位置，将采集像素在转换完成后立即释放。
- 采用的候选在同一个虚拟会话按候选、基线、候选交错测试。覆盖层 PSS 中位数分别为
  376.9、402.8、404.2 MiB，热态映射 P95 分别为 294.9、292.7、345.3 ms。每块 4K 输出少一份
  31.6 MiB 的源像素常驻，整进程 PSS 和延迟尚无稳定改善。阶段 2 继续用同条件对照 renderer。
  [共享缓冲与选区裁切](../../../apps/slint/src/app/capture.rs)
- 新版完整 Linux 门禁 11 项通过，0 项失败、0 项跳过。X11 桌面回归验证剪贴板焦点变化后继续保留复制内容，
  快捷键和托盘触发截图，带标注选区复制与 PNG 像素一致，以及长截图和区域录屏输出。原始输出见
  `target/test-artifacts/slint-migration-closure/stage1-ci.log`。
- `54948f5` 的 QA Debug 在 1280×800 虚拟 GNOME 用托盘直接保存入口，分别抓到展开的日历、快速设置和
  概览。每组关闭前后比较 PNG，目标区域变化分别为 197,500、73,246、334,173 像素，关闭后的同区域
  都恢复原像素。实体全局快捷键触发时的菜单状态、真实应用托盘弹窗、多屏和实体显示器仍待验收。

#### GNOME 系统菜单的截图热键

- 隔离 GNOME 50.1 运行真实 MediaKeys，以同一个键盘组合发送截图热键。提前用一次直接 D-Bus 捕获完成冷启动，
  前后两次无弹窗对照均有一条 `Capture` 调用，覆盖层分别于 188.0 和 164.1 毫秒映射。这个口径含虚拟按键和
  合成器轮询。
- 日历和快速设置打开后，各等 3 秒均没有 `Capture` 调用。概览中收到一条调用并完成冻结，应用请求显示覆盖层，
  概览期间仍没有映射。仅关闭概览就出现同一个覆盖层。证据为
  `target/test-artifacts/slint-gnome-menu-hotkey/overview-exit/` 的运行、D-Bus 和应用日志。
- GNOME 50.0 为普通自定义快捷键只注册桌面和概览，Shell 弹窗进入独立的动作模式。
  [MediaKeys 自定义键](https://github.com/GNOME/gnome-settings-daemon/blob/50.0/plugins/media-keys/gsd-media-keys-manager.c#L720-L737) ·
  [MediaKeys 动作模式](https://github.com/GNOME/gnome-settings-daemon/blob/50.0/plugins/media-keys/shortcuts-list.h#L23-L35) ·
  [Shell 菜单模式](https://github.com/GNOME/gnome-shell/blob/50.1/js/ui/popupMenu.js#L1317-L1321)
- 隔离扩展用额外测试键注册桌面、概览和弹窗模式。日历、快速设置和概览各送出一次捕获请求。夹具等截图冻结
  日志出现才关闭 Shell 弹窗或概览，再用 Slint 工具栏导出 1240×590 PNG。相对关闭态的目标区域变化像素数依次
  为 187,500、64,138 和 186,319，前后两次无弹窗对照差值均为零。三个场景从测试热键到覆盖层映射为
  135.4–138.7 毫秒。原图与日志在 `target/test-artifacts/slint-gnome-menu-hotkey/shell-pixels-final/`。
- 已接入 GNOME 辅助扩展。隔离 GNOME 50.1 运行真实 MediaKeys 和 Ubuntu AppIndicators，使用同一个配置的截图键
  逐次导出日历、快速设置、概览和实际 Clippy 托盘菜单。每个场景恰好收到一次截取请求和一次冻结回执，保存的
  1240×590 PNG 与关闭态的差值分别为 187,500、64,138、186,319 和 94,890 像素，两次关闭态对照差值为零。
  四个场景从按键到覆盖层映射为 109.7–161.9 毫秒，包含虚拟输入和轮询。停用、重新启用和退出后均只保留一次注册。
- 原生快捷键端到端测试覆盖改键、释放旧键、与剪贴板交换键位、Mutter 原生键位冲突，以及配置写入失败回滚。
  最新 Linux 完整门禁 11 项通过、0 失败、0 跳过。日志、PNG 和脚本在
  `target/test-artifacts/slint-gnome-menu-hotkey/integration/` 的 `indicator-ready/`、`native-rebind.log` 和 `ci-local.log`。
  设置页自动化尚未触发保存按钮，冻结失败时的弹窗行为、正式包实体多屏和 1080p/4K 同机 v5 对照仍待验证。

#### GNOME 普通桌面的 Release 热键对照

- `914b620` 的同一份 Linux Release QA 二进制，在隔离 GNOME 50.1 分别启停辅助扩展。两种模式都用配置的
  `Ctrl+Alt+Shift+K`，分别经 Shell 或真实 MediaKeys 启动普通截图。每个分辨率的每条路径各跑 20 次热态，
  以交错顺序核对每次按键的单次触发、实际指针框选，以及导出的 1240×590 PNG 逐像素一致。

| 分辨率 | Shell 按键到映射 P50 / P95 | MediaKeys 按键到映射 P50 / P95 | Shell 确认到落盘 P95 | MediaKeys 确认到落盘 P95 |
| --- | ---: | ---: | ---: | ---: |
| 1920×1080 | 134.8 / 161.8 ms | 136.2 / 163.0 ms | 26.9 ms | 27.0 ms |
| 3840×2160 | 258.0 / 286.3 ms | 258.2 / 278.4 ms | 52.2 ms | 52.3 ms |

- 指标包含虚拟输入和 25 毫秒间隔的轮询。4K 的 P95 相差 7.9 毫秒，低于采样间隔，继续用正式包、实体输入和
  更精确的时间边界复测。旧版 v0.1.21 在隔离 1080p 收到同一个真实热键并记录 Mutter/PipeWire 取帧和前端
  就绪，但夹具未观测到可交互覆盖层，未获得同口径的 v5 比较值。正式包冷态、剪贴板端到端和多屏继续验收。
- 同一 Release 在隔离 GNOME 用外部 GTK 窗口建立焦点，Slint 启动后首次执行截图。Shell 路径 1080p 五次中有
  四次映射并保存，成功样本为 508.3–570.0 毫秒；4K 五次均成功，为 659.3–744.5 毫秒。失败的 1080p 样本在
  D-Bus 上未出现 `Capture`，仍需复测实体输入。MediaKeys 冷态只获得一条有效的 1080p 样本（546.9 毫秒），
  保留冷态对照待验。记录位于同目录的 `cold-registered-*`。
- Release QA 的 SHA-256 为 `e0c1dcd06acb9f0449c23795f6213f25afbb9f23eabf3e16e44d3628c59be8a0`。
  原始记录在 `target/test-artifacts/slint-gnome-menu-hotkey/v5-compare/` 的 `release-1920x1080/`、
  `release-4k-direct/` 和 `pilot-paint-1080/`。 [三平台 CI](https://github.com/51hhh/Clippy/actions/runs/46013283159) ·
  [同 SHA 四架构 Slint QA](https://github.com/51hhh/Clippy/actions/runs/46014875336)

### 阶段 2 · 渲染内存基线

- `54948f5` 的 FemtoVG QA Debug 二进制 SHA-256 为
  `e919577e7a6008e5246a0937d5f3abfba75aab53985275dec29195e6fb75d505`。
  一个隔离 X11 样本中，托盘就绪后 PSS 为 24.39 MiB，打开设置后为 109.55 MiB，
  关窗 12 秒和 60 秒均为 127.32 MiB，进程数为 1。相对托盘基线，堆多 46.39 MiB，
  LLVM 映射多 28.92 MiB，Mesa Gallium 映射多 4.69 MiB。
- 用这组数据定位 FemtoVG/Mesa 的关窗资源。相同提交下仍需复测 Release 与 Skia、实体硬件加速环境，
  50 MiB 发布验收继续使用指定桌面的五轮 60 秒托盘样本。

### 阶段 2 · GNOME 持续采集结果

- 长截图与录屏把冻结帧尺寸带进持续采集。1× GNOME 由 Mutter 直接给出选区，缩放输出按冻结像素裁切。
  流尺寸与冻结时的预期不一致时报告错误。X11 和 GNOME 复用绝对选区坐标的计算。
- GNOME 50.1 的隔离 3840×2160 显示器上，持续采集的 `RecordArea` 从 `(0, 0, 3840, 2160)` 改为
  `(480, 270, 480, 270)`。原始 RGBA 每帧从 31.64 MiB 降至 0.49 MiB。相同输入每组 20 次区域更新，
  取帧 P50/P95 从 24.2/37.5 ms 降至 0.89/1.42 ms。独立采集探针的进程 PSS 中位数从 259.6 MiB 降至
  10.4 MiB。探针同时核对静止帧、区域外变化、正常退出和断流报错。日志见
  `target/test-artifacts/slint-stage2/roi-repeat.log`。
- 同一虚拟输出分别设为 2× 和旋转 90°，持续帧与独立冻结帧裁切像素逐点一致。负原点和反向框选过单测。
  默认新版 `./scripts/ci-local.sh` 11 项通过。共享平台 crate 的 Windows GNU 交叉检查通过，真机和
  多屏热插拔仍待验收。
- 虚拟 GNOME 的 Slint 实际入口生成了可解码的 240×150 VP9 区域录屏，关闭长截图和停止录屏均发出
  会话关闭调用。长截图的虚拟鼠标首轮选区与预设起点有偏差，复测未稳定走到控制窗。平台读帧像素对照
  与完整 X11 交互已通过，GNOME 首轮框选和真实设备交互继续验收。

### 阶段 2 · Release 渲染器实测

以 `b2c5269` 的功能源码为基线，在独立构建目录启用两个渲染器。Slint 1.19.0 QA Release 的 SHA-256 为
`39b21ad2365bea6947d6d8cf51215f211ac2386828ae5705d1a67a0bd5d94db3`。同一个二进制分别用
`SLINT_BACKEND=winit-femtovg` 和 `winit-skia-software` 启动。Skia 0.157.0 的预构建归档与
libvpx 缓存均经过 SHA-256 校验，双渲染器构建中 bindgen 0.73.2 使用 prettyplease 0.3.0。
[Winit 渲染器入口](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/) · [Skia 预构建归档](https://github.com/rust-skia/skia-binaries/releases/expanded_assets/0.157.0)

| 同机隔离样本 | FemtoVG | Skia Software |
| --- | ---: | ---: |
| X11 托盘就绪 PSS | 16.13 MiB | 16.14 MiB |
| X11 打开设置 PSS | 128.45 MiB | 28.78 MiB |
| X11 关设置窗 60 秒 PSS | 129.27 MiB | 28.07 MiB |
| GNOME 1080p 冷态映射 P50 | 518.8 ms | 109.5 ms |
| GNOME 1080p 热态映射 P95 | 139.0 ms | 96.5 ms |
| GNOME 4K 冷态映射 P50 | 633.5 ms | 209.6 ms |
| GNOME 4K 热态映射 P95 | 268.8 ms | 168.3 ms |

内存对照每种渲染器一轮。每组延迟含五次独立冷启动和二十次热采样，起点为 D-Bus 截图请求，终点为
合成器映射全屏覆盖层。两种渲染器各通过 24 项 X11 交互，含截图、标注、透明图片、长截图和录屏。
双渲染器本机 QA deb 解包后用 Skia 再跑同样的 24 项，二进制哈希一致。该包在本机工具链引入
`GLIBC_2.43`，Ubuntu 22.04 需用 Jammy 环境重建并验收。日志集中在 `target/test-artifacts/slint-stage2/`。

Skia Software 进入 Linux 渲染器候选验证。发布选型还需要原生硬件加速、Jammy、Windows 和 macOS 的
显示与包验证，并在指定真实桌面完成五轮 60 秒的托盘 PSS 验收。

#### Ubuntu 渲染器对照包结果

- Linux QA 可通过 `linux_renderer_ab` 从同一个 Release 二进制测试两种 renderer。Slint 1.19 的特性图
  仍启用 Skia 的 GL/Vulkan 绑定，因此固定与实际特性匹配的 `skia-bindings 0.157.0` 归档及 SHA-256。
  `bindgen 0.73.2` 锁定使用与 Syn 3 匹配的 `prettyplease 0.3.0`。
  [Skia 发行归档](https://github.com/rust-skia/skia-binaries/releases/expanded_assets/0.157.0)
- 本机 Ubuntu 26.04 同一 Release 产物的 SHA-256 为
  `b18082711f2c93dff6ab7991aa6cf87f6340b38b5cb177b35d8c45cda17207c5`。
  两种 renderer 各通过 63 条 X11 回归断言，含设置、跨屏截图、选区扫码和查看器重开。
  本机 deb 与 AppImage 的 ELF Build ID 均与测试二进制相同，包内 Skia 许可与上游归档逐字节一致，
  两种包均通过离线 OCR worker 烟测。

| 本机隔离会话 | FemtoVG | Skia Software |
| --- | ---: | ---: |
| X11 托盘就绪 PSS | 20.63 MiB | 19.55 MiB |
| X11 打开设置 PSS | 142.39 MiB | 30.44 MiB |
| X11 关闭设置 60 秒 PSS | 126.04 MiB | 32.97 MiB |
| GNOME 1080p 冷态映射 P50 | 542.4 ms | 116.8 ms |
| GNOME 1080p 热态映射 P95 | 145.0 ms | 94.4 ms |
| GNOME 4K 冷态映射 P50 | 667.3 ms | 210.3 ms |
| GNOME 4K 热态映射 P95 | 268.3 ms | 183.4 ms |

- 内存每种 renderer 采样一次。FemtoVG 关闭设置后相对托盘增加的 PSS 主要来自堆 67.4 MiB、
  LLVM 15.6 MiB 与 Gallium 5.1 MiB。截图从 D-Bus 请求计到合成器映射，分别采样五次冷态和二十次热态。
  修正 4K 夹具的窗口尺寸后复测通过。4K 采样结束后，隔离会话清理阶段 WirePlumber 触发 GLib 断言，
  截图对照已在此前输出结果。
- 首轮默认本地门禁在生成 X11 QA 链接产物时遇到构建盘空间不足。归档并校验两份旧构建后，
  完整门禁复跑 11 通过、0 失败、0 跳过。宿主包要求 `GLIBC_2.43`，Ubuntu 22.04 单独出包。
  真机渲染对照和五轮 60 秒托盘 PSS 仍需记录。
- 日志和校验文件位于 `target/test-artifacts/slint-stage2-renderer-software.evGdKR/`，包括
  `ui-winit-*.log`、`pss-winit-*.log`、`gnome-1920x1080.log`、`gnome-3840x2160.log`、
  `packaging.log`、`package-build-id.log` 和 `ci-local-final.log`。

#### Ubuntu 22.04 实际安装与搜索回归

- `8738a10` 的 Ubuntu 22.04、Windows 与 macOS 原生门禁通过，同一 SHA 的四组 QA 包均已上传。
  Linux runner 切换同一 Release 的 FemtoVG 和 Skia Software 跑 X11 回归后，生成 deb 和 AppImage。
  [三平台检查](https://github.com/51hhh/Clippy/actions/runs/45927845606) ·
  [同 SHA 安装包](https://github.com/51hhh/Clippy/actions/runs/45927850177)
- 下载的两个包通过随包 SHA-256 校验，主程序 ELF Build ID 均为
  `193654626274b349ae3928eb66971d728091658c`。主程序及 OCR worker 的最高 glibc 符号版本均为
  `GLIBC_2.35`，两个包内的 OCR 资源清单和 worker 烟测通过。Ubuntu 26.04 宿主隔离 X11 从 deb 解包程序
  分别运行两种 renderer，并从 AppImage 入口运行 Skia，三组各 63 条断言通过。
- 官方 Ubuntu 22.04.5 容器使用 APT 正常安装 deb，从声明依赖载入 glibc 2.35、PipeWire 0.3.48 和 ALSA。
  安装后的主程序无缺失的 ELF 依赖，也未链接 WebView。安装路径内的 OCR worker 可独立识别。普通用户启动
  Skia 的 deb 和 AppImage，各通过 63 条断言。容器内 AppImage 采用解包运行模式。

| Ubuntu 22.04 容器内同一 deb，隔离 X11 | FemtoVG | Skia Software |
| --- | ---: | ---: |
| 托盘就绪 PSS | 18.72 MiB | 18.84 MiB |
| 打开设置 PSS | 123.51 MiB | 28.09 MiB |
| 关闭设置 12 秒 PSS | 124.31 MiB | 27.39 MiB |
| 关闭设置 60 秒 PSS | 123.76 MiB | 27.22 MiB |

- FemtoVG 首轮执行到搜索复制时，剪贴板仍是上一步的译文。保持同一个已安装二进制，在三次诊断中复现两次。
  两张失败前的画面均显示旧列表，之后才显示唯一匹配的 Unicode 条目和仍聚焦的搜索框。原夹具固定等待
  250 毫秒，冷开面板慢时输入发生在旧布局和查询切换期间。三个冷开搜索、复制和粘贴用例改为等待选中结果及
  分隔线出现后再发送点击或回车，保留原来的实际复制、目标窗口和失焦断言。
- 隔离 X11 在发送搜索输入前暂停被测 Clippy 进程 800 毫秒。同一 QA 二进制下，旧夹具复现搜索复制失败，修正后的
  夹具取得准确的 Unicode 条目。当前源码完整 Linux 门禁 11 通过、0 失败、0 跳过。Jammy 全量复测时两种
  Skia 包各通过 63 条断言。FemtoVG 两轮均走过搜索断言，浅色轮另在扫码前的查看器打开失败，深色轮另在
  编辑器重画矩形失败，保留待查。
- 归档及原始记录在 `target/test-artifacts/slint-stage2-jammy-package.5GJ3hWE7/`，包括 `QA-BUILD.txt`、
  `package-integrity.log`、`clean-jammy.log`、`clean-jammy-search-diagnostic.log`、两组失败前后截图、
  `search-delay-{baseline,candidate}.log`、`clean-jammy-retest.log` 和 `ci-local-search-retest.log`。
  PSS 每种 renderer 采样一轮。实体显卡、最终正式包的五轮 60 秒 PSS 以及实体桌面功能仍需验收。

#### Ubuntu 22.04 实际安装复测 · `28b031c`

- 在干净的 Ubuntu 22.04.5 容器校验 `28b031c` Linux QA tar 内部摘要，实际安装其中的 deb。
  系统加载 PipeWire 0.3.48 和 PulseAudio，依赖检查无缺项。进程在隔离 X11 注册托盘、打开和关闭设置，
  按真实快捷键截图，保存的 140×100 PNG 与固定颜色参照像素相同。
- 通过随包 worker，在隔离 PATH 下读入一张已知文本，返回完整 `CLIPPY RELEASE QA 2026`、四点框及
  0.994 置信度。此轮确认 deb 安装和随包识字入口。
  安装日志见 `target/test-artifacts/slint-ubuntu22-install-28b031c/`。
  [同提交 QA 安装包](https://github.com/51hhh/Clippy/actions/runs/46444870654/job/141939479936)

- 同一 deb 在干净 Jammy 容器实装后，用空 PATH 和包内模型运行仓库五套固定语料的 23 张图。
  输入 PNG 摘要与语料清单一致，所有返回框均落在源图内。四向集 4/4 字符完全正确，行框 Hmean 为 1.000。
  浏览器 UI 的原始行框 Hmean 为 0.856，英文专项空白 F1 为 0.717。阅读顺序取 worker 原始输出，
  Slint 的段落合并与翻译界面沿用各自的端到端验收。
- 压缩状态图新进程首次返回 P95 286.4 ms（12 次），复用一个 worker 的热态 P95 130.2 ms（20 次），
  未清除系统页缓存。该图的 worker PSS 峰值分别为 154.08 和 193.28 MiB，遍历语料峰值 433.72 MiB。
  13 个 worker 都在关闭输入后退出并回收。指标、报告和复测脚本见
  `target/test-artifacts/slint-ubuntu22-install-28b031c/ocr-quality/`。正式候选与实体桌面仍按总验收执行。

#### Ubuntu 22.04 CI 双渲染器包复测

- 从 `914b620` 的 CI 归档取得 deb、AppImage 和 OCR 清单，三份文件的 SHA-256 均符合随包记录。
  两种渲染器使用同一个 deb 解包二进制，链接 libpulse 和 PipeWire，未链接 WebView 运行库。
  隔离 GNOME 50.1 用真实 MediaKeys 和 AppIndicators，日历、快速设置、概览和 Clippy 托盘菜单每次
  只产生一次截图与一次冻结回执。两种渲染器导出的四幅 1240×590 PNG 逐像素一致。

| 宿主隔离 X11 同一 QA deb | FemtoVG | Skia Software |
| --- | ---: | ---: |
| 托盘就绪 PSS | 18.87 MiB | 18.79 MiB |
| 打开设置 PSS | 142.58 MiB | 31.56 MiB |
| 关闭设置 12 秒 PSS | 143.39 MiB | 30.85 MiB |
| 关闭设置 60 秒 PSS | 143.39 MiB | 30.85 MiB |

- Xvfb 每种渲染器各一轮。FemtoVG 关窗后相对起点多 68.05 MiB 堆、29.91 MiB LLVM 和 7.24 MiB
  Gallium 映射，采样时只有一个应用进程。证据在 `target/test-artifacts/slint-914b620-renderer-package/`
  的 `QA-BUILD.txt`、`memory-x11/` 和两个渲染器的截图与日志。最终包须继续做实体显卡与五轮 PSS。
  [同 SHA 双渲染器包](https://github.com/51hhh/Clippy/actions/runs/46014875336)

- 在虚拟 GNOME 50.1 上按实际配置的键位截图。每个分辨率、渲染器和热键路径各 20 次热态，
  同一组的每次 1240×590 PNG 均与直接 D-Bus 捕获的样图等像素。4K 的首次对照在两个渲染器上都曾无法
  映射窗口。测试等待隔离 Shell 进入 `ActionMode.NORMAL` 后，两条路径的 4K 热态全部通过。

| 虚拟屏幕 | 热键路径 | FemtoVG 映射 P95 | Skia Software 映射 P95 | 确认到文件出现 P95，FemtoVG / Skia |
| --- | --- | ---: | ---: | ---: |
| 1920×1080 | Shell | 165.4 ms | 109.2 ms | 26.8 / 26.9 ms |
| 1920×1080 | MediaKeys | 165.0 ms | 111.5 ms | 26.9 / 26.8 ms |
| 3840×2160 | Shell | 288.3 ms | 207.1 ms | 52.4 / 26.7 ms |
| 3840×2160 | MediaKeys | 267.0 ms | 200.1 ms | 52.2 / 27.0 ms |

- 首键追踪中，两次成功热键输入发生在 `NORMAL`，Shell 随即发出加速器事件并交付 `Capture`。
  一次漏触发时焦点已在 GTK 场景，但 Shell 仍为 `NONE`，没有加速器事件或请求。测试用 Shell
  的动作模式确认桌面已进入正常状态，再发出首键。原始状态和失败样本保留在
  `latency-gnome/first-key-trace/`，新结果在 `latency-gnome/desktop-ready/`。
  表中包括虚拟输入和约 25 毫秒的轮询开销，4K 文件出现时间受轮询粒度影响。正式选型还需同机 v5
  实体端到端对照与 Windows/macOS 的显示验证。

- 同一分辨率两种渲染器的 40 张热态截图及一张直接捕获对照图，逐张对照 1240×590 的 RGBA 字节完全一致。
  冷态在正常桌面启动未用过截图的应用进程，再用 Shell 热键端到端框选和落盘。20 次虚拟桌面启动中有 9 次
  未在夹具时限内进入正常动作模式，未启动被测应用。其余 11 次均送达一次请求、映射和落盘。

| 虚拟屏幕 | FemtoVG 有效样本 / 映射 P50 | Skia Software 有效样本 / 映射 P50 |
| --- | ---: | ---: |
| 1920×1080 | 2 / 554.3 ms | 3 / 146.2 ms |
| 3840×2160 | 4 / 697.7 ms | 2 / 254.4 ms |

- 旧版 `v0.1.21` 在确认进入 `NORMAL` 的隔离 1080p 环境收到热键。它记录冻结 91 ms、前端就绪
  累计 336 ms，夹具仍没有观测到可交互覆盖层，也无法取得同口径落盘样本。记录在
  `latency-gnome/v5-ready-pilot/`。这些结果支持把 Skia Software 作为 Linux 优先实机候选，
  最终发布仍按现有渲染器、截图及 PSS 门槛验收。

#### 同一 QA 包的 Intel Arc Wayland 内存对照

- `914b620` 的同一个 Ubuntu 22.04 QA deb 解包程序，在宿主 GNOME 50.1 的独立 1920×1080 Wayland
  虚拟输出上测试。Wayland EGL 使用 Mesa Intel Arc Graphics。每项从实际托盘菜单打开设置，检查窗口
  已绘制，关闭后确认桌面像素复原。两种 backend 各一次，应用进程树均只有一个进程。

| 状态 | FemtoVG PSS | Skia Software PSS |
| --- | ---: | ---: |
| 托盘就绪 | 18.94 MiB | 18.94 MiB |
| 设置已绘制 | 78.98 MiB | 32.56 MiB |
| 关闭设置 12 秒 | 79.02 MiB | 31.04 MiB |
| 关闭设置 60 秒 | 79.07 MiB | 30.80 MiB |

- FemtoVG 从首次绘制开始持有 `/dev/dri/renderD128`，关窗样本仍持有该设备。Skia Software
  全程没有打开 DRM 设备节点。日志在 `target/test-artifacts/slint-v5-compositor-baseline/gpu-memory-normal-914b620/`。
  正式候选、实体显示器和连续五轮空闲 PSS 继续验收。
- Linux 原生 QA 的 `7aa300c` 对照包通过测试并产出 deb、AppImage。核对归档摘要后，用同一独立 GNOME
  夹具各测一轮。从托盘、打开设置、关闭 12 秒到关闭 60 秒，FemtoVG 为 19.38、80.11、80.22、80.27 MiB，
  Skia Software 为 19.49、33.25、31.80、13.56 MiB。Skia 末次单样本低于冷托盘，等待重复测量确认回落水平。
  日志在 `target/test-artifacts/slint-v5-compositor-baseline/gpu-memory-7aa300c/run.log`。
  [同 SHA Linux QA](https://github.com/51hhh/Clippy/actions/runs/46343142105/job/141599227546)
- 同一 QA 二进制再次在宿主 Intel Arc 的隔离 GNOME 会话各测一轮。关窗 60 秒时，FemtoVG 和 Skia 的 PSS
  分别为 81.69 和 31.42 MiB。所有采样的 SwapPss 都为零，两个后端此时的匿名页 PSS 分别为 45.55 和
  6.73 MiB。采样期间宿主在编译，本轮用于诊断，实体桌面的五次正式空闲验收仍待执行。
  日志见 `target/test-artifacts/slint-v5-compositor-baseline/gpu-residency-7aa300c/run.log`。

#### Linux 正式候选的 Skia 软件渲染

- `28c1bf1` 同一个 QA 二进制在隔离 GNOME 1920×1080 中打开设置再关闭。FemtoVG 关窗 60 秒为 74.89 MiB
  PSS，Skia Software 为 31.46 MiB。隔离 X11 播放关窗后 5 秒分别为 126.38 和 29.77 MiB。
- 对照包在 1080p 和 4K 各测每种 renderer 5 次冷态、20 次热态。两种 renderer 保存的 PNG 像素一致。
  从按键到覆盖层绘制，1080p 冷、热 P95 从 563.1、182.9 ms 降至 151.4、136.5 ms，4K 从
  769.1、293.0 ms 降至 270.2、248.0 ms。该对照用于选渲染器，和 v5 的同条件发布验收继续执行。
- Linux x64 正式候选的正常依赖仅编入 Skia 渲染器。未设置 `SLINT_BACKEND` 的正式入口在隔离 GNOME 中，
  托盘就绪 19.80 MiB、设置绘制 32.65 MiB、关窗 12 秒 31.17 MiB、关窗 60 秒 31.05 MiB PSS。
  应用进程未打开 DRM 设备节点。配置了 Clippy 扩展的隔离 GNOME 已保存日历、快速设置、概览与应用托盘菜单。
- 默认 QA 二进制通过完整 X11 桌面回归。其 deb 和 AppImage 解包后均核对 Skia 许可并运行离线 OCR worker。
  Linux 本机门禁 11 项均通过。日志在 `target/test-artifacts/slint-linux-skia-release/`。GNOME 菜单夹具
  完成像素与快捷键断言后，结束会话时记录到测试 compositor 的异常退出。实体桌面连续五次空闲 PSS、GNOME
  实体菜单及其他平台发布验收继续执行。

#### GNOME v5 的框选和落盘基线

- 独立 GNOME 的 `WindowReport` 显示旧版创建了全屏覆盖层，工作区窗口组此时被隐藏。`overview-trigger.log`
  的堆栈追踪到 GNOME 热角触发概览。关闭测试会话的热角后，使用 `v0.1.21` 的原安装二进制和 `914b620` QA
  deb 的 FemtoVG，在同一 1080p 场景用配置快捷键、合成指针和保存动作做端到端试跑。
- `stable-desktop-wayland-pilot/run.log` 的旧版冷、热两张 PNG 与 Slint 冷态的 PNG 均为 1240×590，
  解码后逐像素一致。该轮旧版冷、热首次画出蒙版分别为 615.0、837.7 毫秒，Slint 冷样本 1392.0 毫秒。
  Slint 后续样本未能通过 AT-SPI 找到保存键。Skia 试跑映射并绘制了蒙版，见 `skia-1080p-checked/run.log`，
  夹具在选区的预期位置未检测到工具栏，当前没有可对照的 Skia 落盘样本。
- 记录在 `target/test-artifacts/slint-v5-compositor-baseline/`。这些是少量纯 Wayland 虚拟输出样本，
  1080p/4K P95、剪贴板及正式包的实体桌面测试继续验收。
- `7aa300c` 的 Skia QA 包在同一宿主的隔离 GNOME 会话中使用合成 GTK 场景。夹具关闭启动告警横幅后，
  1080p 和 4K 各执行 6 次 Shell 热键和 6 次 MediaKeys 热键。每次只有一个截图请求，保存的 1240×590 PNG
  与同分辨率的直接 D-Bus 截图逐像素一致。宿主编译期间的采样只用于功能核对。证据在
  `target/test-artifacts/slint-v5-compositor-baseline/skia-painted-smoke-7aa300c/`。
- 同一夹具的旧 v5 MediaKeys 与 Skia QA Shell 路径各完成一次冷态和两次热态截图。两种分辨率中，图像尺寸
  均为 1240×590，同组两版的 6 张 PNG 解码后逐像素相同。1080p 按键到蒙版绘出的热态中位数为
  479.1→116.6 毫秒，4K 为 1027.6→234.2 毫秒。少量样本及宿主并发编译会影响时延结果，旧版使用
  AT-SPI、Slint 使用指针点击保存。正式 P95 与确认到落盘的对照仍需同口径复测。记录见
  `target/test-artifacts/slint-v5-compositor-baseline/compare-painted-7aa300c/` 的两份 `measurements.json`。

#### GNOME v5 与 Slint 正式构建的冷热截图对照

- 在同一台 Core Ultra 5 125H 的隔离 GNOME 50.1 会话依次运行现有 v5 和 `a18d3b8` 的 Slint。
  新版用 `--release --no-default-features --features linux-release` 构建。v5 是本机已安装的
  `0.1.21` 二进制，沿用上一轮对照时的文件摘要。完整 SHA-256、构建特性和宿主信息见 `source-and-host.txt`。
- 两个版本均由虚拟键盘发送同一个已配置的快捷键。1920×1080 选取 1240×590，3840×2160 选取
  2480×1180。两版交替启动，每个动作各取 5 个进程内首次截图与 20 个热态样本。保存都实际点击工具栏，
  以 ext4 最终文件出现完整 PNG 尾块为终点。复制都按 Enter，独立 GTK Wayland 客户端收到完整 PNG 后记时。
  首个框选的时延包括两版一致的约 108 毫秒拖动节奏。每份 PNG 与同场景参考逐像素一致，透明通道也核对为
  全不透明。200 次操作每次都只有一个截图请求。

| 分辨率和动作 | 按键到蒙版 P95 冷 / 热 | 按键到首个框选成立 P95 冷 / 热 | 确认到输出 P95 冷 / 热 |
| --- | ---: | ---: | ---: |
| 1080p 保存 | 708.1→118.3 / 430.6→114.5 | 1893.0→234.1 / 600.6→231.6 | 66.3→50.2 / 70.6→50.0 |
| 1080p 复制 | 485.3→118.2 / 487.9→123.6 | 670.8→236.0 / 685.3→240.2 | 69.5→15.1 / 65.1→18.0 |
| 4K 保存 | 1411.9→199.1 / 1043.7→198.3 | 2776.3→315.3 / 1293.0→314.1 | 139.7→83.0 / 131.9→78.8 |
| 4K 复制 | 973.4→225.6 / 975.8→207.8 | 1194.7→342.7 / 1195.8→324.4 | 177.0→50.1 / 172.1→51.7 |

- 表中单位为毫秒，箭头从 v5 指向 Slint。对照使用软件合成、开启 XWayland，应用配置为内存历史。
  同机实体键盘、多屏和 DPI、正式安装包的发布验收继续按原门槛执行。
- 1280×800 的四个菜单场景各试一次。Slint 的日历、快速设置、概览和实际托盘菜单各收到一次
  `CaptureFromShell`，导出图与按键前菜单参考图逐像素相同。v5 的日历、快速设置和托盘未送达请求。
  v5 的概览收到一次请求，手动退出概览后才出现覆盖层，保存的文件仍保留当时的概览像素。
- 无 XWayland 时 v5 确认复制后报 X11 剪贴板错误。Slint 在 1080p、4K 的外部读取各通过 4 次。
  两个首次样本的确认至收图为 1070.9、1071.6 毫秒，应用同时报告剪贴板确认超时。各三次热态为
  14.1–16.5、57.0–63.2 毫秒。首次确认超时继续按 Wayland 发布路径排查。
- Slint 保存直接写一次 PNG。前台复制用 PNG 作为 Wayland 供给格式，普通原生剪贴板写图后历史监听还可能
  从 RGBA 再编码入库。这里核对了实际输出、开始和完成时间，编码开销及次数的动态对照继续验收。
- 时间样本、菜单原图、两个版本的日志和测试脚本位于 `target/test-artifacts/slint-v5-closure-a18d3b8/`。

##### 纯 Wayland 首次复制的确认

**Goal** 首次从截图或自有窗口复制时及时确认 compositor 已接收选区。需求 ID SLINT-MIGRATION-CLOSURE-01。

**Requirements** 必须保留真实窗口焦点和输入序号校验。当前 Wayland 来源收到合成器转发的有效格式读取请求时，
该请求可确认当前选区已发布，与收到自回显的选区标记共用提交逻辑。未确认、席位或来源变化继续走原有失败路径。

**Acceptance Criteria** 在无 XWayland 的隔离 GNOME 上用启动后的第一张图复现确认超时，记录报错和实际 PNG。
修复后重新开始进程，在 1080p、4K 各验证五次首次发布，使用实际 GTK 独立进程读取并核对 PNG。裁切、焦点和
现有超时仍通过回归。正式候选的实机操作仍按总验收范围执行。

**Out of Scope** 更换后台剪贴板授权、修改历史存储格式和弱化 Wayland 输入序号要求。

##### 纯 Wayland 首次复制复测结果

- 修复前的跟踪中，首次 `set_selection` 后约 0.37 毫秒合成器已向本次来源请求 `image/png`。
  选区回显只发到 Winit 的数据设备，前台确认队列没收到自己的标记。1 秒后清理待确认来源并报告失败，
  外部 GTK 随后才读到图像。热态的自回显则送到两个设备。有效格式读取请求和自回显现在共用来源确认。
  [Wayland 数据传输协议](https://raw.githubusercontent.com/wayland-mirror/wayland/main/protocol/wayland.xml)
- 用相同 `linux-release` 构建特性和隔离 GNOME 场景复测。每个分辨率 5 个首次、15 个热态样本，
  40 次均由外部 GTK 取到完整 PNG，匹配修改前的参考图，应用没有再报确认超时。额外协议跟踪再验证一轮
  首次和后续复制。

| 分辨率 | 确认到收到完整 PNG 首次 P50 / P95 | 热态 P50 / P95 |
| --- | ---: | ---: |
| 1080p | 15.2 / 22.4 ms | 14.9 / 19.3 ms |
| 4K | 57.5 / 59.0 ms | 59.4 / 67.8 ms |

- 首次 P95 取五次中的最大值。修复前的 1070.9、1071.6 毫秒各来自一次首次样本。复测的原始时戳、
  二进制和代码摘要、测试脚本和协议日志位于 `target/test-artifacts/slint-wayland-first-copy/`。其他 Wayland 会话与正式包的实际
  操作继续按原计划验收。

- 修正后的完整 Linux 本地门禁 11 项通过、0 失败、0 跳过。门禁日志保存在同目录的 `ci-local.log`。

##### 复用 Wayland Portal 中本次已发布的 PNG

**Goal** 降低复制大图后剪贴板监听入库的 CPU 与内存开销。需求 ID `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** 仅复用系统已确认且当前会话仍持有的 Clippy PNG。监听仍是唯一入库入口，继续核对所有者代次、
压缩字节上限、历史摘要和清理条数。已有入库 PNG 的字节与摘要应一致。外部图片继续经现有解码、尺寸校验和标准化。

**Acceptance Criteria** 在无 XWayland 的隔离 GNOME 通过系统对话框授权。核对实际截图复制到原生 GTK 和
SQLite 历史的像素、PNG 编码次数和字节摘要。用外部透明 PNG 核对重新入库，并覆盖剪贴板所有者切换和连续复制。
用同一 4K 输入对照复制到接收及历史记录完成的耗时、内存峰值。完整 Slint 本地门禁继续通过。

**Out of Scope** 截图落盘的原子写入、授权流程、外部 PNG 的标准化和原生 RGBA 后端。

在隔离 GNOME 50.1 禁用 XWayland，用系统对话框授予键盘和剪贴板权限。两版 4K 会话按原版、候选、
候选、原版顺序各跑八次，对应选区编码摘要逐份一致。原版每次两次编码、一次解码，候选每次只编码一次。
GTK 收到与 SQLite 保存的 PNG 字节一致，继承历史摘要。外部 GTK4 提供的透明 PNG 仍经解码与标准化，
输出与旧路径的摘要相同，所有者切换、连续复制及会话关闭均通过。

| 从确认复制开始采样 | 原版 | 候选 |
| --- | ---: | ---: |
| GTK 收到完整 PNG P95 | 81.2 ms | 75.0 ms |
| SQLite 出现图像记录 P95 | 150.8 ms | 81.9 ms |
| 复制期间采样的最高进程树 PSS | 117.7 MiB | 97.0 MiB |

GTK 接收的中位数为 65.8 ms 和 66.8 ms。确认到入库期间在独立进程采样，数据来自带编解码计时的
Release 对照。真实桌面空闲 PSS 按发布清单另测。证据在 `target/test-artifacts/slint-portal-png-c09b71c/`。

无计时输出的 Release 复验两次 4K 复制和入库，摘要与对照一致，外部透明 PNG 验证通过。无剪贴板
授权的混合缩放 GNOME 另过四项跨屏与旋转屏的复制和保存。Ubuntu 22.04 完整本地门禁 11 项通过、
0 失败、0 跳过。实体桌面继续按发布验收清单验证。

### 阶段 2 · Windows WGC 接入结果

- Slint 的长截图和区域录屏经过共享区域读取器打开一个 WGC 会话。回调把最新原生帧留在容量为一的缓冲中，
  实际读取时才按冻结选区做 GPU 到 CPU 的拷贝。首帧等候上限为 3 秒，已有画面的静止等待为 16 ms。
  帧尺寸变化、显示器关闭或读回错误会终止取帧，正常退出释放待取帧并关闭会话和帧池。
- 新版默认 Linux 门禁 11 项通过。Windows GNU 交叉检查覆盖 Slint 入口、平台 crate 和 vendored xcap，
  Slint 入口检查停用默认录屏编码特性。Windows 测试二进制在隔离 Wine 中完成 15 项帧交接、尺寸、
  初始化回滚和关闭测试。真实抓帧探针能枚举虚拟显示器，创建 WGC 对象时 Wine 返回 `0x80040111`。
- Windows 真机继续验证 10/11 的画面、旋转和热插拔、暂停继续、录制时另截一张图及实测延迟。
  本轮原始证据见 `target/test-artifacts/slint-stage2-wgc/`。
  [WGC 区域读帧](../../../apps/legacy-tauri/native/vendor/xcap/src/windows/wgc_region_reader.rs) ·
  [Microsoft WGC 显示器接入](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createformonitor)

### 阶段 2 · macOS 持续采集接入结果

- macOS 12.3 起，长截图与区域录屏经共享区域读取器创建一个 ScreenCaptureKit 流。流按选区配置像素尺寸，
  回调只保留最新的 IOSurface，需要画面时才映射并转为 RGBA。静止画面可重复交付，空白、挂起和流停止清除
  旧画面。枚举、启动与等待首帧共享 5 秒，停止回调等候上限为 2 秒。
- macOS 11–12.2 仍走 CoreGraphics。QA 和正式安装包共用屏幕录制用途说明，正式打包校验实际最低版本及
  Mach-O 对 ScreenCaptureKit 的链接情况。打包脚本的 Intel 和 Apple Silicon 配置及生成的 plist 已通过离线验证。
- `MACOSX_DEPLOYMENT_TARGET=11.0` 下，`clippy-platform` 的 Intel 和 Apple Silicon 交叉 clippy
  均通过 `--all-targets -- -D warnings`。Linux 首轮在既有音轨测试与 X11 搜索复制用例上失败，完整复跑为
  11 项通过、0 失败、0 跳过，覆盖 4 个新增选区、像素与帧交接用例。原始证据见
  `target/test-artifacts/slint-stage2-macos/`。
- 动态加载及原生 IOSurface 读回用例已加入平台测试，待 Mac runner 执行。真实安装、TCC 权限、Retina 和旋转像素、
  拔屏重开与采集延迟留在实机矩阵。
  [macOS 区域流](../../../crates/clippy-platform/src/capture/macos.rs) ·
  [Apple ScreenCaptureKit 帧处理](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos) ·
  [Apple ScreenCaptureKit 队列与延迟](https://developer.apple.com/videos/play/wwdc2022/10155/)

### 阶段 2 · 非 GNOME Wayland 持续采集结果

- 长截图和区域录屏经共享区域读取器打开一条由 ScreenCast Portal 授权的流。PipeWire 在任务线程中处理
  画面，只转换选区并保留最新一帧。Portal 缺失和 180° 旋转在隔离 Sway 中走原有抓图路径，用户拒绝和
  错屏会结束当前任务。
- Sway 1.11、wlr Portal 0.8.1 与 PipeWire 1.6.2 上，1280×720 输出的 320×180 选区像素与冻结图一致。
  合成画面变化后首次读取返回新像素，单次读取已到达帧用时 0.1 ms，静止帧等待一个 40 ms 更新窗。
  测试覆盖同一流多次读取、拒绝、取消后迟到响应、同尺寸错屏、1.25× 缩放、改分辨率、断开重开及
  用户选择超过 5 秒。实际 Slint 界面用原生虚拟指针验证长截图追加、取消和托盘停止待授权录屏，
  随后生成可解码的 240×150 VP9 成品。
- 该 wlr 组合的自动映射权限为 `PROT_NONE`，早期探针在读首帧时崩溃。现有 Portal 路径按 PipeWire
  提供的 fd 和范围做只读映射，并检查文件长度。GNOME 4K 独立用例复核 480×270 像素、静止帧及会话退出。
- Linux 本地完整门禁在指定 `CARGO_TARGET_DIR` 上 11 项通过、0 失败、0 跳过。默认工作盘首跑因空间
  不足未完成。平台层 Windows GNU 交叉 check 及 macOS 两架构交叉 clippy 通过。
- 保留 KDE 等缺少直接冻结协议的合成器入口验收。Portal 仅授权整屏，选区裁切在应用内进行，GPU 格式和
  旋转流元数据另走专项验证。原始证据见 `target/test-artifacts/slint-stage2-portal/`。
  [授权](../../../crates/clippy-platform/src/capture/screencast.rs) ·
  [持续接收](../../../crates/clippy-platform/src/capture/screencast_stream.rs) ·
  [ScreenCast Portal 规范](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html) ·
  [PipeWire 1.6.2 映射实现](https://github.com/PipeWire/pipewire/blob/1.6.2/src/pipewire/stream.c#L936-L982)

### 阶段 2 · Wayland Portal 首帧实现与待验项

- 不具备直接冻结协议时先由 Portal 选择显示器。冻结后只归还后续缓冲，持续任务接续同一条流。
  隔离 Sway 通过安全上下文隐藏 screencopy 和 xdg-output，覆盖单屏几何识别、拒绝后重试、取消回收、
  240×150 PNG 和剪贴板逐像素一致、长截图接续。该夹具的剪贴板由独立 Xvfb 提供。
- 额外的显示契约探针验证了授权后源窗口更新、显示模式变化后拒绝交接，以及缺少逻辑几何的同尺寸双屏拒绝。
  虚拟 GNOME 4K 继续得到与冻结图一致的 480×270 选区，直接冻结的 Sway 回归验证了既有持续采集路径。
- 窗口销毁通知和 Wayland 同连接 roundtrip 单独使用时，Sway 的录屏第 0 帧仍可能有旧选框。追加帧头
  追踪发现，关闭前采集的帧可以在恢复后才到达，另有干净帧在恢复命令之前已采集。现以系统授权返回和
  覆盖层销毁分别作为冻结、持续采集的时间边界，原有 GNOME 和直接冻结路径沿用既有入口。
- 隔离 Sway 在底层测试表面提交换色后再确认，核对静止、换色及快速确认的 8 次录屏。每次只授权一次，
  解码第 0 帧和后续画面逐像素符合阈值，停止后释放会话。测试也覆盖拒绝重试、静态截图复制与保存、
  长截图复用源和取消。原始证据见 `target/test-artifacts/slint-stage2-kde/`。
- 嵌套 KWin 6.6.7 在隔离 Wayland/OpenGL 会话中能选屏并交付 MemFd 画面。未校验时间戳的首张 PNG
  包含刚关闭的 KDE 系统选择器。追加源帧检查后，9 张有效像素帧的 PTS 均为 0，无法判定对应时刻。
  此情况仅得到错误反馈和会话释放。KDE 截图和持续任务待在原生输出上复测时间戳、选屏窗关闭动画及像素。
  [KWin 帧头来源](https://github.com/KDE/kwin/blob/v6.6.4/src/plugins/screencast/screencaststream.cpp#L636-L645)
- 去掉临时追踪后，完整 Linux 本地门禁为 11 项通过、0 失败、0 跳过。相同源码也通过了直接冻结的
  Sway 回归、4K 虚拟 GNOME 的 480×270 选区像素对照，以及输出模式变化和同尺寸错屏拒绝。
  Windows GNU 的 Slint QA 入口在关闭默认录屏编解码特性时交叉检查通过，Apple Silicon 平台层交叉
  clippy 通过。Windows、macOS 的截图仍需在目标系统取得原生画面。

#### 阶段 2 · 独立 KWin 输出复现选屏器与选区残影

- KWin 6.6.7 使用独立的 `Virtual-0` 1280×720 输出和 OpenGL。实际 Slint QA 在系统选屏器授权一次后
  显示覆盖层，保存的 240×150 PNG 中有 7,350 个像素偏离纯色底图。选区横跨原选屏器边缘，PNG
  仍可见白色选屏器。保存后 PipeWire 流已释放。该次现象发生在现有源时间戳检查通过后。
- 同一路径的独立采集探针观察授权响应、PipeWire 帧头和三个源像素位置。首帧 PTS 晚于响应约
  48.3 毫秒，仍包含选屏器。三个位置首次同时恢复底色的帧 PTS 晚于响应约 215.0 毫秒，到达约
  227.4 毫秒。KWin 的输出采集时钟取该输出最近一次呈现时刻。
  [KWin 输出时钟](https://github.com/KDE/kwin/blob/v6.6.4/src/plugins/screencast/outputscreencastsource.cpp#L98-L101)
- 在测试进程内把连接 PipeWire 推迟 250 毫秒，默认动画时一次 PNG 与底图逐像素一致。只在隔离配置把
  动画时长设为两倍后，用相同等待仍有 4,500 个偏离像素。默认动画的换色录屏完成并释放了同一会话，
  15 个解码帧中的第 0 和第 1 帧仍含 Slint 选区边框，其余 13 帧在既定像素阈值内。
- 探针验证了固定等待对动画速度敏感，选屏器和应用覆盖层各有一次合成边界。下一候选需验证能观测到前者
  消失的接口，并单独对照应用覆盖层结束绘制后是否仍会进入录屏。保留静止、换色、快速确认与单次授权的
  像素验收，KDE 真机结果仍待补。
- 原始证据位于 `target/test-artifacts/slint-stage2-kde/` 的 `kde-virtual-clock-pixels.log`、
  `kde-virtual-frame-timing.log`、`kde-virtual-connect-delay250-final.log` 和
  `kde-virtual-connect-delay250-slow.log`。对应 PNG 为 `kde-virtual-chooser-in-frame.png`、
  `kde-virtual-delay250-default.png`、`kde-virtual-delay250-slow.png`、
  `kde-virtual-recording-first.png` 和 `kde-virtual-recording-second.png`。

#### 阶段 2 · KDE 选屏器与 Wayland 覆盖层交接修复

- 独立 KWin 6.6.7 输出在授权响应后约 206 毫秒结束默认的 `scale` 动画，双倍动画约 396 毫秒。
  KDE 路径连续两次确认 `activeEffects` 中没有窗口关闭特效，再连接 PipeWire。持续任务接续时先提交透明覆盖层，
  等合成器处理该帧再销毁覆盖层。采集按销毁时间丢弃旧帧，交接超时会结束任务并释放会话。
  [KWin Effects 接口](https://github.com/KDE/kwin/blob/v6.6.4/src/org.kde.kwin.Effects.xml#L2-L5)
- 默认、双倍和关闭动画三组都导出了逐像素一致的 240×150 PNG。每组从第 0 帧起对照 16 帧 VP9，均在颜色误差
  阈值内，每项操作各授权一次。另从独立 Wayland 客户端读取等像素 PNG，手动长截图追加 48 像素并导出
  240×198 等像素 PNG，取消后确认原会话关闭。系统选屏器取消后可重新授权。
- 隔离 Sway 复测了直接冻结和 Portal 两条路径。Portal 的 8 轮录屏均从第 0 帧通过像素对照。隔离 GNOME
  复测了 v5 路径的两份精确窗口截图。完整 Linux 本地门禁 11 通过、0 失败、0 跳过。Windows GNU Slint QA
  交叉检查和 macOS 双架构平台层交叉 Clippy 通过。实体 KDE、多屏混合 DPI 和同一 SHA 原生 CI 待验收。
- QA 二进制 SHA-256 为 `8928dfbb1a6edbaa000e4c4c5bbf9d56c4bee981ceb1b0f9050a3a51677639b5`。
  证据位于 `target/test-artifacts/slint-stage2-kde/`，包括 `kde-effects-{default,slow}.log`、
  `kde-boundaries-{default,slow,disabled,cancel}.log`、`kde-boundaries-native-workflow-final.log`、
  `sway-{portal,direct}-boundaries-final.log`、`gnome-boundaries.log` 和 `ci-local-boundaries.log`。

### 阶段 3 · X11 输入基线

- 在独立 Xvfb 中使用有固定页眉的确定性滚动页。原生输入在四个方向各收到目标滚轮事件，绘制的选区像素
  与对应页位置一致，到页尾后画面保持原位。第二个同进程窗口覆盖选区时，从根窗口坐标查到的原生窗口 ID
  随之改变，关闭后恢复。该基线覆盖输入和目标识别，Slint 自动步进和最终长图留在本阶段接入验收。
  测试日志见 `target/test-artifacts/slint-stage3-x11/scroll-target-baseline.log`。

### 阶段 3 · X11 自动滚动和直接输出

- 框选后的长截图保持一个选区读取器和拼接会话。X11 后端确认控制窗已隐藏，向锁定窗口发送单个滚轮
  步进，再按画面稳定情况追加。托盘停止、用户移动指针或换窗后保留已拼接结果。退出会撤销输入许可。
  直接复制、原子保存和贴图共用当前拼接像素，撤销及进入编辑器仍可用。
- 隔离 Xvfb 的 GTK 测试页验证十个自动滚动和输出场景。向上、向下输出 320×312，向左输出 392×240，
  向右撤销一次后输出 368×240，PNG 和逐像素对照图一致。向下用例保留固定页眉，低纹理用例保持首帧，
  换窗后新旧窗口都没有收到后续输入。已验证停止后取消、用户接管指针、自然结束复位和滚动中退出。
- 新版完整 Linux 门禁 11 项通过、0 失败、0 跳过。直接冻结 Sway 和 Portal 方式的手动长截图回归通过。
  Windows GNU 的 QA 入口交叉检查未启用录屏编解码，macOS Apple Silicon 的平台层交叉检查通过。
  日志见 `target/test-artifacts/slint-stage3-x11/`。

### 阶段 3 · Windows 和 macOS 自动滚动接入结果

- 采集和输入共同匹配选区冻结时的输出名称及原点。Windows 使用物理像素，macOS 使用对应 `CGDisplayBounds`
  的逻辑点。原生控制窗隐藏与激活目标共享 500 毫秒起步期限，窗口变化或用户接管指针停止输入并保留拼接结果。
- 隔离 Wine 验证了实际目标窗收到上下左右四个独立滚轮事件、控制窗确实隐藏和指针复位。前台窗口切换或用户
  移动鼠标后无额外事件。Windows GNU 的 Slint QA 入口通过交叉检查，使用关闭默认录屏编解码的配置。
- macOS Intel 和 Apple Silicon 平台层通过 `--all-targets` 交叉 clippy，最低目标为 11.0。Slint 整应用
  Apple Silicon 交叉检查停在 `ring` 的 C 构建，Linux 环境缺 Apple SDK。真实 Retina、权限、多屏及
  Windows 10/11 的 WGC、混合 DPI 与更高完整性窗口继续在原生安装包上核对。
- 完整 Linux 本地门禁 11 项通过、0 失败、0 跳过，再次覆盖 X11 的十项自动滚动和精确输出。
  当前结果未覆盖同一 SHA 的原生 CI。日志见 `target/test-artifacts/slint-stage3-native/`。

### 阶段 3 · Wayland 组合能力基线

- 隔离 GNOME 的 RemoteDesktop v2 与 ScreenCast v5 接受同一未启动 session 上的 Pointer 和单 Monitor
  选择，随后成功关闭 session。隔离 Sway 的 wlr Portal 提供 Monitor，RemoteDesktop 接口缺失。
  原始日志见 `target/test-artifacts/slint-stage3-wayland/`。

### 阶段 3 · Wayland 自动滚动接入结果

- 控制窗显式请求当前任务的单显示器取帧和指针权限。关闭旧读取器后启动组合会话，对照冻结的显示器名称、
  逻辑位置及尺寸和协商像素。GNOME 与其他 Wayland 共享 Winit 控制窗销毁确认。使用关闭后带时间戳的
  区域帧核对最后一次提交的画面，指针定位后再次比较，再发一格滚轮。PipeWire 只转换并保留最新选区。
- 1280×800 隔离 GNOME 用系统对话框授权。上下左右每次收到四个预期滚轮事件，到页尾自动停止。
  纵向 PNG 320×312、横向 PNG 392×240，和确定性测试页逐像素一致。拒绝第一次授权后可导出原像素，
  再次授权后只打开一个 PipeWire 连接。目标变化时无新滚轮并回到手动追加，托盘停止后无迟到滚轮。
  夹具用 Wayland 滚动增量判方向。 [Mutter 离散滚轮](https://github.com/GNOME/mutter/blob/50.1/src/backends/meta-remote-desktop-session.c#L835-L846) · [GTK3 事件映射](https://github.com/GNOME/gtk/blob/gtk-3-24/gdk/wayland/gdkdevice-wayland.c#L1454-L1494)
- 隔离 Sway 通过手动长截图与 8 轮静止、换色和快速确认的录屏首帧像素回归。Linux 完整门禁
  11 项通过、0 失败、0 跳过，Windows GNU QA 入口交叉检查使用关闭默认录屏编解码的配置。
  记录见 `target/test-artifacts/slint-stage3-wayland/gnome-serial-matrix.log`、`sway-manual-and-first-frame-xvfb.log`
  和 `ci-local-wayland-final.log`。实体多屏和混合 DPI、KDE 及同一 SHA 原生 CI 仍待验收。
- 同一 QA 二进制在隔离 GNOME 使用 Shell 停止共享处理函数触发实际撤权。Portal 发出 Closed，原画布
  可逐像素导出，没有滚轮调用，授权入口可重新打开。日志见
  `target/test-artifacts/slint-stage3-wayland/gnome-system-revoke-final.log`。

#### 阶段 3 · KDE 旋转屏长截图

- KWin 6.6.7 对 2×、90° 旋转的 400×640 逻辑输出提供 800×1280 像素流。自动滚动沿用冻结截图
  的显示方向和尺寸校验。手动重新选屏后等待 KWin 选屏器收起，再从同一输出读取新区域帧。
- 单旋转屏上下左右各有四次预期滚轮事件，指针保持在原逻辑选区中心。到页尾停止，纵向 340×472 和
  横向 532×280 的 PNG 与参考图逐像素一致。普通横屏和双倍动画时长分别复跑。拒绝权限时可导出原图。
- 双屏布局的组合授权返回没有输出位置的工作区流。应用关闭该授权，再次使用系统选屏器选择右侧旋转屏
  后可手动追加，340×344 的导出图与参考一致，期间未发送自动输入。
  [KDE 组合授权实现](https://github.com/KDE/xdg-desktop-portal-kde/blob/v6.6.7/src/remotedesktop.cpp#L179-L190)
- 隔离原生会话 8 项全部完成，授权均按场景关闭，应用由托盘正常退出。Ubuntu 22.04 完整本地门禁
  11 项通过、0 失败、0 跳过，实体 KDE 显示器仍待验收。
  日志、协议跟踪和像素对照见 `target/test-artifacts/slint-kde-autoscroll-a86e2fa/`。

### 阶段 4 · Linux 原生帧时钟与静止分段

- GNOME 与标准 Wayland Portal 的区域录屏把有效 PipeWire 帧 PTS 投影到共享会话时钟。静止时沿用最近画面，
  由编码器按固定帧率推进分段。恢复时过滤暂停期间采集的旧画面。
- 隔离 GNOME 的 60 秒分段在停止前生成了可解码的 900 帧文件。整段接受 5 张源画面并输出 920 帧，
  暂停时显示过的像素未进入成片，恢复后的更新已录入。隔离 Sway 的 8 轮均只授权一次，首帧和后续画面的
  像素对照通过。VP9 合成测试验证了下一个源帧到达前已有可独立解码的分段。
- 完整 Linux 本地主机门禁 11 项通过、0 失败、0 跳过。日志见 `target/test-artifacts/slint-stage4-media/`
  的 `ci-local-recording-clock.log`、`gnome-recording-clock-ready.log`、`sway-recording-clock.log` 和
  `vp9-static-segment-fixed.log`。原生 Windows/macOS 视频时钟和真实音源长时同步继续验收。

### 阶段 4 · GStreamer 回放基线

- GStreamer 1.28.2 的 `playbin + appsink` 在本机解码了合成 VP9/Opus WebM，以及 Sway 门禁录制的
  240×150 最终文件和独立分段。三份文件均取得 RGBA 首帧，准确定位至 3.000 / 0.350 / 0.350 秒，
  正常到达播放结束并返回 Null 状态。首帧单次实测分别为 37.6、28.8、28.7 毫秒。
- 测试使用静音音频接收器。从运行时原型到原生应用还需补开发依赖与三平台随包插件，真实音频设备、
  同步、恢复合并产物和播放器候选对照继续验证。日志见
  `target/test-artifacts/slint-stage4-media/playback-gstreamer-matrix.log`。

### 阶段 4 · Windows 和 macOS 原生帧时钟接入

- WGC 把合成器的 QPC 帧时间和回调观测时间随区域像素交付。ScreenCaptureKit 通过 Core Media 把窗口服务器
  的 Mach 显示时间转到主机单调时钟。录屏按新帧更新，长截图仍能读取最后画面。
- Windows GNU 的平台层、独立 xcap WGC 和关闭默认录屏编解码的 Slint QA 入口交叉检查通过，
  平台测试二进制已构建。隔离 Wine 在启动时无法写入服务套接字，测试未运行。macOS 两个架构的
  平台层 `--all-targets` 交叉 clippy 通过，目标为 11.0。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过，xcap 固定源码校验通过。原生采集、真实音源
  和同一提交三平台原生 CI 继续验收。日志见 `target/test-artifacts/slint-stage4-native-clock/`。

### 阶段 4 · 有声产物回放对照

- 用现有 VP9/Opus 编码器与有界交错器生成 15 fps 的有声 WebM，保留原始文件、独立分段和正式恢复函数
  合并的文件。共享 WebM 读取器、libvpx、Opus 与现有 BT.709 换算逐包解出三份文件，合并件包含
  60 帧视频和 192,000 个有效 PCM 采样帧。短文件从头遍历能定位，索引跳转和系统声音输出继续验证。
- GStreamer 的视频和音频 `appsink` 对三份文件均能定位并播放至结束，实际解出的 PCM 帧数等于定位后的
  预期帧数，关闭后返回 Null。Clippy 当前把画面按 BT.709 编码，文件未声明矩阵。默认 RGBA 协商使红色样本的
  通道最大偏差达到 15 级；请求原生 I420 并按 BT.709 解释后，六个首帧/定位样本最大偏差为 1 级。
  样本使用测试接收器，真实音频设备、长时定位和三平台干净安装的运行库闭包继续验证。
- 原始记录与夹具见 `target/test-artifacts/slint-stage4-playback/` 的 `decoder-production-order.log`、
  `gst-av-compare.log`、`gst-av-i420.log`、`probe.rs` 和 `gst-compare.py`。
- 同一批文件改用隔离 PipeWire-Pulse 音频输出，分别定位到 1.000、1.000、2.600 秒。输出监听端收到
  439.8、619.5、620.2 Hz，三次都正常播放至结束并断开音频流。使用本地虚拟设备，长时同步和物理设备继续验收。
  日志见 `target/test-artifacts/slint-stage4-playback/gst-pulse-output.log`。

#### 阶段 4 · VP9/WebM 色彩标记

- 原生 KDE 回归的 340×280 导出片采用 BT.709 有限范围的 I420。针对独立原生截图的稳定区域，FFmpeg
  默认 RGB 解码平均绝对误差为 4.726，GStreamer 为 5.961。VP9 关键帧与 WebM 视频轨都缺少矩阵标记。
- 单轨和双轨封装复用现有 libwebm API，声明矩阵、有限范围、8 bit 及 4:2:0。新录制用 libvpx 色彩控制
  同步标记 VP9 帧头。用同一源像素从正式 writer 产出测试片，FFmpeg 默认误差降至 1.139，GStreamer
  降至 2.284。Rust 用例分别检查关键帧头、轨道字段、静音与有声恢复。
  [WebM Colour 字段](https://www.webmproject.org/docs/container/#colour) ·
  [libvpx 色彩控制](https://github.com/webmproject/libvpx/blob/v1.16.0/vpx/vp8cx.h#L465-L477)
- 对以前的真实 KDE 分段重新封装，31 个 VP9 包逐包一致。GStreamer 读取恢复后的轨道标记，平均误差
  降至 2.284。FFmpeg 读取旧的未标记帧头，误差仍为 4.726。双轨合成夹具原件、恢复件解出 2,400 和
  4,800 帧有效 PCM，所有 VP9 包逐包核对。实际音源和长时同步仍按发布清单验收。

- 隔离 KDE 的正式 Release 从系统选屏到导出跑过默认和双倍动画。导出件与原件逐字节一致，共解码
  31 帧与 29 帧，暂停画面未混入，继续录制后的新画面可见。未强制指定矩阵时 FFmpeg 两组首帧平均误差
  均为 1.139，GStreamer 均为 2.284。Ubuntu 完整门禁 11 通过、0 失败、0 跳过。原始输出、像素
  差异及日志见 `target/test-artifacts/slint-webm-color-966617e/`。

### 阶段 4 · Linux 显式音源路由

- 隔离 PipeWire 的默认节点在线时，修改前对不存在的显式目标返回了连接成功。显式源现在禁止自动回退、
  移动与重连。复测两台虚拟输出均可指定连接，缺失目标返回 `defined target not found`。
  [WirePlumber 路由规则](https://pipewire.pages.freedesktop.org/wireplumber/policies/linking.html)
- 隔离虚拟设备未交付有效 SPA 音频帧头，持续采音和录制中拔出仍需真实设备验收。计划继续使用既有音频
  时间戳合同。原始记录见 `target/test-artifacts/slint-stage4-audio-devices/`。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口以默认录屏编解码和 WASAPI
  功能通过交叉检查。相应日志为 `ci-local-routing.log` 与 `windows-qa-routing.log`。
  真实 Windows 音源和采集行为继续由原生安装验收。
- 新版设备目录已做过 UI 草稿。隔离 X11 键盘选中非默认设备、关闭录屏库、移除设备并重开后，
  下拉框回到「无声」，启动录制也未拦截失效选择。改用控件的选中值回调和在窗口边界读取该值两种方式
  均复现。恢复已验证的默认音源界面，下一轮先做可独立重现的 Slint 选择状态探针。
  草稿与验收日志分别为 `audio-catalog-ui-draft.patch`、`audio-ui-selected-label.log` 与
  `audio-ui-retained-selection.log`。

### 阶段 4 · 指定录屏设备界面

- 最小 Slint 1.19 窗口对照复现了隔离 X11 未给目标窗口焦点时的选中值丢失。明确赋予窗口焦点后，
  索引和值绑定均收到四次真实按键更新，Rust 在窗口关闭时仍能读到最后选择。
- 恢复基于控件值的实现。设备枚举在后台单次运行，刷新和关窗前均按当前目录解析选中值，再以原生设备
  身份保留选择。启动录制前先核对选择，创建会话时固定设备。当目录发现设备已移除时，下拉框显示
  设备失效并在创建录屏清单之前报告错误。
- 完整应用在隔离 X11 选中非默认 PipeWire 输出，关窗后移除设备并重开，仍显示设备不可用。
  失效选择会被拦截，重新选择无声后产出可解码 VP9 文件。最小探针和正式应用测试分别位于
  `target/test-artifacts/slint-stage4-audio-devices/slint-selection-probe/focused.log` 与
  `target/test-artifacts/slint-stage4-audio-devices/audio-ui-focused.log`。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。关闭录屏音频特性时通过 Clippy 严格检查，Windows
  GNU 的 Slint QA 入口以默认录屏编解码和 WASAPI 功能通过交叉检查。实际硬件音频与录制中拔出继续验收。
  日志分别为 `ci-local-devices.log`、`no-audio-devices.log` 和 `windows-qa-devices.log`。

### 阶段 4 · Slint macOS 系统声接入结果

- 录屏库在 macOS 13 起提供系统声选项。音频 worker 复用动态 ScreenCaptureKit 加载、显示器校验和主机时钟，
  仅注册音频输出。首个视频帧后才启动流。暂停关闭音频流并清除缓存，恢复按新启动时刻筛掉迟到样本，
  正常停止继续提交已到达的尾部。共享 VP9/Opus 录制和分段恢复沿用现有格式。
- 通过 Core Media 的 PCM 拷贝接口读原生缓冲。回调最多缓存 8 个包，格式异常或队列满会报错。
  媒体层按 100 毫秒拆块，以流同步时钟换算出的源 PTS 落入共享会话时间线。
  [平台音频源](../../../crates/clippy-platform/src/capture/macos/audio.rs) ·
  [录屏音频适配](../../../crates/clippy-media/src/recording/platform/macos_audio.rs)
- 使用 macOS 11.0 目标对平台和媒体层的 Intel、Apple Silicon 构建图做了 `--all-targets` 交叉 Clippy。
  Windows GNU 通过关闭录屏编解码特性的 Slint QA 严格检查。日志位于
  `target/test-artifacts/slint-stage4-macos-audio/`。`84e768a` 的 macOS 原生 CI 通过了交错、分平面、单声道
  Core Media 缓冲、时间戳拆块和系统声选项测试。权限、自身音频排除、暂停和 30 分钟同步仍需实机验收。
  [macOS 原生 CI](https://github.com/51hhh/Clippy/actions/runs/45865306493/job/140066511904)

### 阶段 4 · macOS 麦克风重采样移入共享媒体层

- PCM 合同和 Rubato 重采样原样迁入媒体 crate。旧版显式录屏 QA 引用同一实现，版本、许可和供应链检查通过。
  新版日常构建按原有系统声路径运行，麦克风的原生设备入口待接入。
- 共享层通过全部 13 项合同测试和带 feature 的严格 Clippy。覆盖单/双声道布局、44.1/48/88.2/96 kHz、
  抗混叠、包边界、暂停丢弃和停止封尾。Windows GNU 和 macOS 双架构的同 feature 交叉 Clippy 通过。
  三平台的共享录屏测试已将这组用例纳入命令。
  日志见 `target/test-artifacts/slint-stage4-macos-audio/microphone-resampler-shared.log` 和
  `microphone-resampler-shared-clippy.log`。新版 Linux 完整门禁 11 通过、0 失败、0 跳过，见
  `ci-local-shared-resampler.log`。

### 阶段 4 · Slint macOS 麦克风接入结果

- macOS 15 起录屏库可选择默认或指定麦克风。枚举仅在录屏库打开或刷新时后台运行。选择固定后按设备 ID
  捕获，设备不可用或录制中断开时返回错误。Job 在创建新录屏会话前确认权限，停止或退出可以取消等待。
- 回调使用独立的麦克风输出，将 Core Media 原生 PTS 换算到与视频共用的主机时间。在媒体 worker 用相对
  源采样位置判断连续性，处理真正的间隔。48 kHz PCM 直接提交，其他支持的采样率复用 Rubato。暂停丢弃
  已排队数据和滤波状态，正常停录排空原生回调，再封尾并提交最后一块。
- Linux 完整门禁 11 通过、0 失败、0 跳过，定向合同 17 项通过。macOS Intel 和 Apple Silicon 平台/媒体
  层以 11.0 目标通过交叉 Clippy。Apple Silicon 对象的 `LC_BUILD_VERSION` 记录 11.0，无新增设备常量的强
  导入。签名 hook 用替身命令验证只在 DMG 组装前给主应用加 Audio Input 权限，两套包许可校验通过。
- 本地证据位于 `target/test-artifacts/slint-stage4-macos-audio/`，包括 `slint-microphone-contracts.log`、
  `ci-local-slint-microphone.log`、`slint-microphone-*-apple-darwin.log`、`slint-microphone-mach-o-imports.txt`
  和 `slint-microphone-package-hook.log`。同一 SHA 原生 CI、实际 DMG 和 macOS 15+ 的权限、设备拔出及
  30 分钟同步继续验收。

### 阶段 4 · Slint 录屏双源混音结果

- 录屏库可为下次录制同时选择系统声和麦克风。两个设备按各自的原生身份保留，录屏时由同一工作线程和
  会话时钟构造音源。Linux/Windows 分别选择两路设备，macOS 15 起可将默认系统声与选中的麦克风混合。
- 8 kHz 麦克风分包经过 Rubato 时，旧混音器在 125 毫秒先提交了 960 帧静音，后续拒收第一个包含声音的包。
  已接受、仍在滤波的 PCM 现在限制静音的提交范围。复测第一个 20 毫秒块含预期音量，空闲后交付滤波尾部并
  恢复静音。继续使用 100 毫秒迟到窗口和一秒队列预算。
- 生产编码器以两路合成信号生成 1.2 秒录像。完整文件有 18 个 VP9 帧及一条包含 57,600 帧 PCM 的
  48 kHz 双声道 Opus 音轨。三个独立分段各有 19,200 帧 PCM。由录屏库恢复合并后，三个区间仍能解出
  440 Hz 与 730 Hz，幅值约为 0.20 与 0.15。FFmpeg 8.0.1 解码退出码为 0，解析诊断也出现在其自身编码
  的对照样本上。
- 隔离 X11 使用虚拟 PipeWire 设备选择两路指定设备，关闭再打开录屏库时保留选择。删除系统音源后保留
  麦克风选择，尝试录制时提示设备不可用，未创建会话清单。三平台的实体设备、权限、录制中拔出和
  30 分钟音画同步继续验收。
- Linux 完整门禁 11 通过、0 失败、0 跳过。开启 Linux、Opus 与 macOS 重采样特性的录屏测试 407 通过、
  2 忽略，Slint 设备选择用例 3 通过。macOS 双架构的平台和媒体层通过交叉 Clippy。证据位于
  `target/test-artifacts/slint-stage4-macos-audio/`，包括 `ci-local-slint-mixed-audio.log`、
  `slint-mixed-ui-final.log`、`slint-mixed-tones-paced-decode.log` 和 `slint-mixed-tones-recovered.log`。

### 阶段 4 · Windows 录屏控制浮窗结果

- Windows 10 2004 起按选区和捕获屏幕摆放浮窗，在开始 WGC 读取前，对顶层 HWND 同步设置
  `WDA_EXCLUDEFROMCAPTURE`。调用失败时先隐藏浮窗，经既有录屏启动检查后继续走托盘控制。
  较早版本用选区外的物理矩形，并检查实际摆位、移动、大小和缩放变化。
  [Windows 系统接口](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)
- 7 项共享控制窗测试覆盖 Windows build 19041 门槛、安全边界、无可用区域、负原点和原生排除的全屏摆放。
  Windows GNU 的 Slint QA 构建图含默认 VP9 和音频，应用与平台层通过 `--all-targets` 严格 Clippy。
  证据见 `target/test-artifacts/slint-stage4-audio-clock/windows-control-slint-verified.log`。
- 串行重跑 Linux 完整门禁 11 通过、0 失败、0 跳过。隔离 X11 复验了控制窗在选区外、暂停、恢复、停止
  和导出字节一致。日志为同目录下的 `ci-local-windows-control-final.log`。
- 在 Slint 1.19 的事件回调中复现了 `show()` 返回时 Winit 原生窗口尚未创建。Windows 10 2004 起改为先等
  隐藏 HWND 就绪，再设置捕获排除，WGC 成功启动后显示同一窗口。等待期间保持窗口隐藏，排除调用失败时
  延用托盘控制。隔离 X11 的 Winit 探针确认原生窗口在隐藏时已可用，并在显示后保持同一身份。
- Windows 原生界面仍需验证全屏与混合 DPI，检查实际 WGC 视频中浮窗下方的像素、暂停恢复及排除失败后的控制路径。

### 阶段 4 · macOS 录屏控制浮窗结果

- macOS 12.3 起按显示器的逻辑点摆放浮窗。主线程等隐藏窗口就绪后读取 AppKit 窗口编号。采集线程在同一份
  ScreenCaptureKit 枚举中核对显示器，并匹配唯一且属于本进程的窗口，再把它放入捕获排除列表。会话完成首帧
  后才显示浮窗。窗口匹配失败或启动阶段已经取消时保持隐藏。
- Linux 完整门禁 11 通过、0 失败、0 跳过，X11 实际回归覆盖摆位、暂停、继续、停止和导出。Windows GNU
  的 Slint QA 与平台层、macOS Intel 和 Apple Silicon 的平台和媒体层以 11.0 目标通过交叉 Clippy。证据见
  `target/test-artifacts/slint-stage4-macos-control/` 下的 `ci-local-controls-final.log`、
  `slint-native-window-readiness-final.log`、`windows-controls-verified.log` 和 `abi-*-apple-darwin.log`。
- 两个平台仍需用实际安装包验证浮窗下方的录制像素、混合 DPI 与停止启动中的会话。macOS 还需验证窗口枚举
  和实际屏幕录制授权。

### 阶段 4 · GStreamer 库内回放结果

- `qa-build,recording-playback-gstreamer-qa` 启用录屏库内播放。校验和解码在专用线程，`appsink` 限一帧，
  UI 的待取画面也只保留最新帧。进度定位合并为最新请求，回列表、切片、开始录制或关窗会停止并回收管线。
- Linux 隔离 X11 使用正式录屏清单写入原件、独立分段和恢复件，点击录屏库的播放按钮。三份均在暂停时定位到
  预期色块，色阶误差至多 2 级。恢复播放后系统输出约 440、620、620 Hz。自然播放完成和播放中关窗均无残留
  音频流。原件另通过后退再前进定位。单次按钮到可见首帧为 160–186 毫秒。
- 关闭宿主的 GStreamer 系统插件搜索并使用新 registry，限定在 11 个实际用到的插件内，三份 WebM 回归
  通过。插件文件合计 2,381,720 字节，Linux 宿主的核心与间接依赖另计。隔离 Debug 单进程采到托盘
  PSS 33.6–34.9 MiB，播放关窗后立即采到 132.4–162.0 MiB。正式包的内存和关窗回落继续按真实桌面验收。
- 同一隔离桌面把默认和候选 Debug 构建各启动两次。两轮空托盘 PSS 分别为 31.9–32.0 和 34.6–34.9 MiB。
  打开录屏库并关闭后静置 0.6 秒，两版分别为 132.0–132.7 和 135.2–143.6 MiB。此对照没有启动播放。
- 三份 WebM 的 `SeekHead` 均可直接找到 `Cues`。两个 2 秒原件各有一个起始索引，恢复文件多一条
  2 秒处的 cluster 索引和块编号。轻量候选可从前一个有效关键帧推进，并要覆盖 Opus 的预读和尾部裁切。
- 完整 Linux 门禁在 `/tmp` 的 tmpfs 上 11 通过、0 失败、0 跳过。默认 Windows GNU QA 构建和启用
  候选播放器的 Linux 严格 Clippy 通过。宿主完整插件环境还解码了既有 MJPEG 诊断 AVI 至正常结束。
- 原始证据见 `target/test-artifacts/slint-stage4-playback/` 的 `gst-slint-library-matrix.log`、
  `gst-slint-curated-runtime.log`、`gst-slint-host-memory.log`、`webm-cue-scan.log`、`diagnostic-player.log`、
  `ci-local-embedded-tmpfs.log`、`gst-slint-clippy-final.log` 和 `windows-default-embedded.log`。
  系统音频使用虚拟设备，三平台干净安装与轻量候选对照待验收。
  [GStreamer 部署](https://gstreamer.freedesktop.org/documentation/deploying/index.html)

### 阶段 4 · 轻量索引解码结果

- `clippy-media` 的可选 `recording-playback-native` 特性按产物 ID 选择录屏、在同一文件句柄校验 SHA-256，
  流式读取 `SeekHead/Cues` 来定位关键帧。音视频各自保留读取位置。视频待取队列最多放一个编码包，需要推进
  多帧时只把最后一张到时间的画面转换成 RGBA。Opus 预读后按采样序号裁除首尾填充。
- 有声原件、独立分段、恢复文件分别定位到 1.000、1.000、2.600 秒。解析出的目标画面与对照色阶误差不超过
  2 级，尾段 PCM 分别为 48,000、48,000、67,200 帧，倒退都能重回首帧。独立解码器的短样本索引到出帧
  为 1.1–1.7 毫秒，带视窗和音频设备的路径继续测量。
- 1 fps、30 分钟的无声文件定位到 29 分 50.5 秒后，显示 29 分 50 秒的正确画面，解码检查点少于 64 次。
  另测恢复件末尾、选中第二个分段、音频尾填充、首包预跳过、文件篡改和校验取消。实际 2×2 VP9 复现了
  libvpx 96/48/48 的行距，现可正常生成缩略图。
- 同一套三份 PCM 通过独立 CPAL 探针送往虚拟系统输出。0.16 ALSA 路径三次都输出了正确音调，首回调后
  时间从主机单调时钟转到流内时间。0.18.2 的原生 PulseAudio 路径选定同一个虚拟输出，请求 480 帧缓冲后，
  三次分别收到 93、93、131 个携带样本的回调，预测播放时间均递增，结束后音频流断开。探针提前解码短片，
  有界流式队列、长时音画同步和 Slint 控制器仍需接入。CPAL 0.18.2 的 CoreAudio 要求 macOS 14.2，
  与当前 11.0 部署要求有差距。 [CPAL 平台要求](https://github.com/RustAudio/cpal/blob/v0.18.2/README.md#minimum-supported-versions)
- 完整 Linux 门禁 11 项通过，启用轻量解码的媒体测试 386 项通过，严格 Clippy 和 Windows GNU 媒体层
  交叉检查通过。日志见 `target/test-artifacts/slint-stage4-native-playback/` 的 `ci-local-indexed.log`、
  `indexed-media-tests.log`、`indexed-media-clippy.log`、`indexed-windows-cross-permitted.log`、
  `indexed-real-fixtures-final.log`、`native-cpal-alsa-final.log` 和 `native-cpal-pulse-fixed480.log`。

### 阶段 4 · 轻量候选库内播放结果

- 首轮有声回归在出首帧前报音频队列供给不足。隔离的 PipeWire-Pulse 探针连续 6 次观测到
  `build_output_stream` 返回之前已经请求了 960 帧，设备尚未解除暂停。现在先填充 7,680 帧容量的 PCM
  队列再创建流，预填样本以解除暂停为时间下界，后续样本按设备预测时刻推进。
- 用正式编码器生成 3840×2160、15 fps 的有声样本。原顺序跳到 1.74 秒需要约 159 ms 才出目标帧，
  音频已启动且出现欠载。现在先解出目标帧再创建新流，保留队列上限，并记录首次欠载的请求量和缺帧数。
  调整顺序后的首轮仍出现一次欠载。最终源码的独立探针 30 次跳转通过，其中 15 次在后台编译期间运行。
  链接与 Slint 相同的媒体库又通过 25 次。隔离录屏库中再做 5 次正反跳转，每次显示目标像素并替换音频流，
  关窗后流已回收。五次 UI 跳转耗时 218–326 ms，包含点击注入和虚拟设备轮询。
- Linux QA 在同一个录屏库入口播放有声原件、独立分段和恢复件，暂停定位的像素误差至多 2 级。
  恢复播放后监听到 440 Hz 或 620 Hz，三份均正常播放结束。暂停释放旧流，恢复件播放中跳转会更换流，
  关闭窗口能清掉音频流。系统默认输出、无声录像和无效指定设备均在隔离环境通过。
- 同源码分别构建两种 QA 播放器，使用隔离 X11 和虚拟 PipeWire-Pulse。早期对照交换过启动顺序，
  最终构建每种候选各测 3 个样本。首帧计时包含注入点击，内存是单个应用进程的瞬时 PSS。

  | 最终构建同机样本 | 轻量候选 | GStreamer |
  | --- | ---: | ---: |
  | 点播放到可见首帧 | 107.7–160.2 ms | 160.2–186.3 ms |
  | 暂停定位到可见目标帧 | 26.4–108.1 ms | 54.0–133.9 ms |
  | 托盘就绪 PSS | 33.3–34.0 MiB | 33.5–34.2 MiB |
  | 播放中 PSS | 120.7–151.1 MiB | 135.2–165.1 MiB |
  | 关窗后立即采样 PSS | 123.3–153.2 MiB | 139.3–168.4 MiB |

- 早期构建首次生成 GStreamer 插件 registry 时，原件出首帧用时 1,205 ms。恢复件 2 秒处同时改变画面和音调。
  最终构建监听到音调变化相对捕获到画面变化的差值，轻量候选为 +3.7 ms，GStreamer 为 +23.0 ms。
  该测量包含桌面采样和 20 ms 音频监听分块。继续用真实设备和长片验证音画同步、负载及流回收。
- 轻量候选的 Linux 动态依赖有 `libasound.so.2`，未加载 GStreamer 运行库。媒体测试 387 项通过，
  两个候选同时启用的代码图通过严格 Clippy。正式播放器选型继续按跨平台默认输出、30 分钟同步及干净安装验收。
- 最终源码通过完整 Linux 本地门禁，11 项通过、0 项失败、0 项跳过。Windows GNU 默认 Slint QA 构建通过
  交叉检查。Windows 和 macOS 原生运行仍需实测。
- 证据位于 `target/test-artifacts/slint-stage4-stream-playback/`。包括 `pulse-startup-probe.log`、
  `native-library-final.log`、`native-comparison-final.log`、`gstreamer-comparison-final.log`、
  `candidate-builds-final.sha256`、`clippy-slint-qa-*-ready.ldd`、
  `stream-4k-before-seek-start-order.log`、`stream-4k-after-seek-start-order.log`、
  `stream-4k-diagnostics-*.log`、`stream-4k-with-background-build-*.log`、
  `stream-4k-app-graph-*.log`、`stream-4k-library-final.log`、`native-stream-media-tests-final.log`、
  `player-stream-clippy-verified.log`、`ci-local-stream-playback-final.log`
  和 `windows-default-stream-playback-final.log`。

### 阶段 4 · Linux QA 安装包原生回放结果

- Linux QA 在测试和出包中启用原生回放，deb 明确声明 ALSA 运行库，AppImage 使用宿主的
  `libasound.so.2`。工作流校验链接并记录 `recording_playback=pulseaudio`。
- 本机 Ubuntu 26.04 生成 deb 和 AppImage。两个包的 Slint ELF Build ID 均为
  `58d44e89a10f285f6dfff8c2e4ac1fa407a18fdc`，与 Release 构建相同，两个包内的 OCR worker 均通过烟测。
  沙盒中 linuxdeploy 子进程退出，宿主复跑出包成功。AppImage 在本机 NTFS 临时目录无法创建链接，
  同一文件使用 `TMPDIR=/tmp` 后通过启动。
- 隔离 X11 从 deb 解包程序和 AppImage 入口启动录屏库，使用各自会话的默认 PipeWire-Pulse 输出。
  有声原件、独立分段和恢复件通过首帧、暂停定位、实际音频、播放结束和关窗回收。恢复件播放中定位会替换
  音频流。无声录像和指定设备不可用分别通过播放和错误反馈验证。
- 六次瞬时进程树样本的空托盘为 17.5–21.6 MiB，关播放窗后为 112.3–146.0 MiB。AppImage 的
  数据包含启动包装进程。60 秒资源回落、真实设备长时同步与 Ubuntu 22.04 干净安装继续验收。
- 完整本地门禁 11 通过、0 失败、0 跳过。开启回放特性的宿主测试 85 通过、1 忽略。证据在
  `target/test-artifacts/slint-stage4-linux-player-package.qRyZJ0/` 的 `package-host.log`、
  `packages/SHA256SUMS.txt`、`deb-ui.log`、`appimage-ui.log` 和 `ci-local.log`。

#### Ubuntu 22.04 的 PulseAudio 回放

- 使用 `8738a10` 的同一套 CI deb 和 AppImage，在干净 Ubuntu 22.04.5 容器验证 PulseAudio 15.99.1 的
  默认虚拟输出。服务端校验 256 字节 Cookie，应用以同一个普通用户运行。两种包均通过有声原件、独立分段和
  恢复件的首帧、暂停、定位、播放结束、关窗释放及退出。监听端测得 439.5、619.5、620.5 Hz，恢复件播放中
  定位替换原音频流。另验证无声片段，以及不可用的显式播放设备反馈。
- 在另外的隔离无 Cookie 会话，`pactl` 可连接，deb 和 AppImage 都在音频连接时显示
  `IO error: failed to fill whole buffer`，PulseAudio 服务端记录 protocol error。当前 CPAL 0.18.2 依赖的
  `pulseaudio` 0.3.2 在找不到 Cookie 时发送空字段；Jammy 服务在检查会话授权前会解析固定 256 字节字段。
  [Rust 客户端](https://docs.rs/crate/pulseaudio/0.3.2/source/src/client.rs) ·
  [PulseAudio 服务端](https://github.com/pulseaudio/pulseaudio/blob/v15.99.1/src/pulsecore/protocol-native.c#L2359-L2363)
- 同一 Jammy 服务并开两条仅供实验的 Unix socket。一条保留原生 Cookie 和用户凭据校验，另一条允许匿名。
  用原版和补齐 256 字节空字段的 CPAL 探针各测试一次。有效 Cookie 下，两份探针均请求了 960 帧，错误
  Cookie 均被拒绝。文件确实不存在时，补齐字段只让匿名 socket 成功。需要认证的 socket 仍拒绝 Rust 候选，
  官方 `pactl` 可用同 UID 凭据连接。固定字段长度只修复协议解析，后续优先验证官方 libpulse 输出适配，沿用
  默认／显式设备选择、有界 PCM 队列和现有播放时钟验收。Windows WASAPI、macOS AudioUnit 和录制采集时钟
  沿用现有接口。 [官方客户端认证代码](https://github.com/pulseaudio/pulseaudio/blob/v15.99.1/src/pulse/context.c#L584-L615)
- 系统 libpulse 探针用同一 UID 和缺失的 Cookie 路径，成功打开 Jammy 默认虚拟输出。暂停态查询返回有效的零
  延迟，启动后前三批共 1,440 帧的延迟均有效。相同探针在 PipeWire-Pulse 1.6.2 连续提交 44,640 帧，93 批
  均取得有效延迟，范围 0–33.56 毫秒。 [libpulse 流时钟](https://docs.rs/libpulse-binding/2.30.1/libpulse_binding/stream/struct.Stream.html#method.get_latency)
- 在同一个 Jammy 容器内从 libpulse 15.99.1 编译并运行轮询探针。原顺序在 0.9 秒内写出 1,440 帧；先填满
  暂停态缓冲并调整预缓冲量，开始后仍只写出 960 帧。两种顺序都经同 UID 认证通过，并有初始延迟数据，均未达到
  持续供给。轮询候选收束。后续对照现有 CPAL 写回调，验证 libpulse 写请求的交付节奏、回压和关窗回收。
- 记录位于 `target/test-artifacts/slint-stage2-jammy-package.5GJ3hWE7/` 的 `clean-jammy-playback-cookie.log`、
  `playback-cookie-output/`、`clean-jammy-playback.log`、`playback-retest-output/`、`jammy-pulse-auth-matrix.log`、
  `libpulse-play-clock.log`、`libpulse-play-pipewire-clock.log` 和 `libpulse-jammy-local-buffer.log`。
  这是短片的虚拟默认输出验收。AppImage 包装进程的单进程 PSS 不用于整包内存指标。真实设备的长时同步和
  音源采集仍按原计划验证。

#### Linux QA 回放的 libpulse 输出

**Goal** 让录屏库在使用 Unix 用户凭据的 Linux 音频会话中正常播放有声文件。需求 `SLINT-MIGRATION-CLOSURE-01`。

**Requirements** Linux QA 使用宿主 libpulse 完成认证，由写回调消费现有有界 PCM 队列。保留 48 kHz
双声道、原有两个 480 帧周期的缓冲请求和暂停态预填；用实际流延迟推算已提交样本的播放时刻。指定设备
在开启流后核对实际名称，设备不存在或流中断时报告原因。初始化有时限，暂停、定位和关窗释放流和回调。

**Acceptance Criteria** 在 Jammy PulseAudio 和 PipeWire-Pulse 的隔离会话跑原件、独立分段和恢复件。
核对同一用户缺少有效 Cookie 时的输出、可听时长与音调、暂停定位和关闭后移除流。核对无声件、无效
指定设备、deb 及 AppImage 的运行依赖。最终实机和长时验收见本计划末尾。

**Out of Scope** 变更 Linux 录制采集时钟、Windows WASAPI、macOS AudioUnit、正式发布播放器选型。

- C 写回调在 PipeWire-Pulse 1.6.2 的默认流连续写出 62,464 帧（约 1.3 秒）。经典 Jammy 的冷空
  `module-null-sink` 首轮仅取得初始请求，1.3 秒时读索引为 0，插值位置仍前进，不能单独作为播放证据。
  标准程序及 20 毫秒延迟的监听流参与后，同一写回调在 Jammy 持续写出 61,440–62,400 帧，监听端捕获
  1.80–1.83 秒有效波形，含暂停后的重新启动。关闭共享内存的对照也通过。PipeWire 对不存在的名称曾
  自动分到默认输出，需按实际名称校验。原始记录在
  `target/test-artifacts/slint-libpulse-write.xCkEdlDj/`。
  [Jammy 虚拟 sink 的初始块时长](https://github.com/pulseaudio/pulseaudio/blob/v15.99.1/src/modules/module-null-sink.c#L53-L55)

- 同一宿主 QA 构建在独立 X11 上连接 PipeWire-Pulse 1.6.2 与 Ubuntu 22.04.5 容器中的 PulseAudio 15.99.1。
  两个服务的有声原件、独立分段和恢复件均通过首帧、暂停、正反定位、播放结束及关窗回收。
  Ubuntu 22.04 服务启用正常的本地认证，客户端无有效 Cookie。三份片段听到 1.00、1.00 和 1.40 秒有效音频，
  对应 439.5、619.5 和 620.6 Hz。恢复件播放中定位会替换旧流，无声和无效设备分支也通过。
- PipeWire-Pulse 上指定有效输出，4K 有声录像连续五次正反定位及关窗通过，测得 194.3–432.9 毫秒，包含
  点击和画面轮询。媒体库原生回放特性的 392 项测试与严格 Clippy 通过。Linux QA 改用 libpulse 链接，
  deb 声明 `libpulse0`。证据位于同目录的 `host-default.log`、`host-4k.log`、
  `host-client-jammy-retest.log` 和 `rust-media-{tests,clippy}.log`。
- 完整本地门禁 11 项通过、0 失败、0 跳过，见同目录的 `ci-local-libpulse.log`。
- 同一 CI `1cb28d2` 的 deb 和 AppImage 校验 SHA-256 后在全新 Ubuntu 22.04.5 容器运行。APT 安装 deb，
  AppImage 用其提取运行模式。两种包均在同 UID、缺客户端 Cookie 的 PulseAudio 会话通过有声原件、独立分段、
  恢复件、正反定位、暂停、结束与关闭回收，试听获 439.5、619.5 和 620.5 Hz。无声和无效设备通过。
  deb 声明并链接 `libpulse0`，动态依赖检查通过。记录见 `jammy-ci-native-1cb28d2.log`；真实设备和长片仍待验证。
  [Ubuntu 门禁](https://github.com/51hhh/Clippy/actions/runs/46003492524) ·
  [Linux QA 出包](https://github.com/51hhh/Clippy/actions/runs/46003501657/job/140520799533)

#### 阶段 4 · 正式安装包原生回放结果

- 新盘的 NTFS 工作区用 ext4 构建目录和临时目录通过正式回放特性的严格 Clippy，媒体测试 415 项通过。
  两项真实 PipeWire 采集测试仍需实体设备和采集授权。AVI 原件与中断分段、正反定位、取消和受损索引均有覆盖。
- 正式入口的优化开发构建在隔离 X11 和 PipeWire-Pulse 跑通有声 WebM 原件、独立分段和恢复件。监测到
  1.02、1.02 和 1.40 秒的声音及对应音调。用 v0.1.21 写入器生成的双色 AVI 通过正反定位和自然结束。
  应用进程的 `PATH` 为空目录。
- 同一构建通过发布打包脚本生成未签名测试 deb 和 AppImage。deb 声明 `libpulse0`，实际链接 libpulse 和
  PipeWire。AppImage 的运行进程加载包内 libpulse。两种包的 OCR 校验与启动、解包后的原生 WebM 和 AVI
  回放均通过。关窗释放播放线程和音频流。FemtoVG 在隔离 X11 的两次托盘 PSS 分别为 26.3 和 26.5 MiB，
  关窗 5 秒仍为 144.8 和 146.3 MiB，正式包的实机复测继续执行。
- `./scripts/ci-local.sh` 全部 11 项通过，0 失败、0 跳过。发布脚本 7 项测试通过，`actionlint` 核对四份工作流。
- 证据在 `target/test-artifacts/slint-stage4-release-playback/` 的 `post-move-*` 日志。正式发布构建、
  Windows/macOS 安装和实体设备长时同步仍按最终门槛验收。

#### 阶段 4 · 文本朗读原生输出结果

- Slint 直接传递 HTTP 已校验的 MP3 字节，由 Symphonia 的 MP3 和 Core 模块按需解码。朗读保留源采样率，
  与录屏复用有界立体声队列和系统输出。两个包配置附带所用版本的 MPL 2.0 许可及对应源码地址。
- Linux 发布候选在隔离 X11、空 `PATH` 中，从文本工具点击朗读单词 `hello`。虚拟设备录得 540 ms 的有声片段。
  再次朗读后关窗，单次测量 6.7 ms 内观察到音频流移除。合成 24 kHz 单声道和 44.1 kHz 双声道的实际输出
  分别为 440/440 Hz 和约 442/882 Hz，取消用例 13.3 ms 内观察到释放。测试矩阵仍需 Windows/macOS 真实设备。
- 同一候选复测有声 WebM 原件、独立分段、恢复件和旧版 AVI，通过播放、定位和关窗回收。定向媒体与翻译测试
  共 483 项通过，严格 Clippy 通过。Linux 完整门禁 11 项通过，0 失败、0 跳过。
- 现有在线端点的一条合成英文测试句返回 HTTP 500，单词成功。日志及合成设备验证见
  `target/test-artifacts/slint-native-speech/`。

### 阶段 4 · Windows 轻量播放器结果

- Windows QA 共用已有的索引解码、PCM 队列和画面。播放时通过 WASAPI 共享模式打开 48 kHz 双声道流。出包步骤
  以相同特性编译测试和安装包，并在 `QA-BUILD.txt` 记录 `recording_playback=wasapi`。
- Windows 原生任务产出 NSIS 和 MSI，并从 MSI 解包运行 OCR worker。最后生成 `QA-BUILD.txt` 时，工作流
  传入的连字符键不符合既有字段语法。Windows 和 macOS 都使用下划线键，发行脚本的测试直接验证工作流参数。
  [Windows 出包结果](https://github.com/51hhh/Clippy/actions/runs/45897197292/job/140173928972)
- 交叉链接 Windows x64 探针后，在独立 Wine 与 PipeWire 会话中检查真实解码像素和输出。原件、独立分段和恢复件
  均通过正反定位与自然结束。虚拟默认输出分别收到 1.000、1.020 和 1.400 秒有效信号，测得 441.0、620.4 和
  619.7 Hz。暂停保持媒体位置并释放流，继续播放建立新流，关窗所用的播放器释放路径移除活动输出。无声段在
  指定无效设备时仍能正常定位和结束，有声输入会报告设备不可用。
- Linux 共享媒体播放器测试 392 通过，含该特性的 Windows GNU Slint QA 入口和媒体层通过严格交叉 Clippy。
  日志在 `target/test-artifacts/slint-stage4-windows-playback/` 的 `wine-player-verified.log`、`wine-controls.log`、
  `linux-shared-player-tests.log` 和 `windows-player-clippy.log`。原生 Windows 安装和真实输出设备仍需实测。
- 首次本地门禁在 X11 文本工具的结果复制断言失败。同一应用源码在录屏探针结束后串行重跑，文本用例通过，完整
  Linux 门禁 11 通过、0 失败、0 跳过。日志为同目录的 `ci-local-windows-player-intel-ort-serial.log`。

#### 阶段 4 · Windows 录屏库读写清单交错

**Goal** 录屏库在 Windows 读取会话状态时，可以与同进程录屏的周期分段并行工作。读到的清单是一份完整快照。

**Requirements** Windows 按会话目录名协调清单读取句柄与最终替换。同一会话的读句柄关闭后才替换清单，
用固定数量的锁槽，临时文件写入、JSON 解析和已提交产物提升在这个临界区之外完成。Windows 测试的清单观察器
也通过生产读取路径打开和关闭句柄。外部共享冲突继续使用原有探针、重试预算和原子提交顺序。
[既有清单共享合同](../specs/2026-10-02-recording-manifest-sharing.md) ·
[原生 CI 复现](https://github.com/51hhh/Clippy/actions/runs/45891503734/job/140155066481)

**Acceptance Criteria** 用生产 journal 和允许 `FILE_SHARE_DELETE` 的读取句柄重现错误 5。固定同一会话内的
读取与提交交错，读句柄关闭后核对真实分段、最终清单、私有权限和文件哈希。复验永久共享冲突、只读目标和
已有恢复测试。Windows 原生门禁与 Wine 结果分别记录。

**Out of Scope** 扩大权限错误重试、替换 Win32 原子提交接口、修改媒体格式以及改变 Linux/macOS 的文件行为。

`f87cfa7` 的原生 Windows 门禁再次收到错误 5。现有临时共享夹具按第三帧的发送时间开始倒计时，
该事件早于编码线程实际尝试替换。改为在真实替换失败、生产代码确认可重试后释放目标读句柄，
再检查首段落盘、后续帧和最终文件。保留原重试预算、权限分类和永久冲突用例。
[本次 CI 原始失败](https://github.com/51hhh/Clippy/actions/runs/46401107804/job/141787514616)

- Windows GNU 的生产 journal 回归在隔离 Wine 中用同一清单的共享读取句柄复现错误 5。协调句柄后，
  实际 AVI 分段提交完成，最终清单、帧数和文件摘要符合预期。只读目标及未经证实的权限错误沿用原处理。
  定向用例 3 项通过。Wine 全组中仍有私有 ACL 断言失败，Windows 原生共享和权限继续按原要求验收。
- AVI 和双轨测试实际轮询运行中清单的路径统一使用生产读取函数，保留 Stop 前提交及已提升产物的断言。
  原始证据位于 `target/test-artifacts/slint-stage4-windows-manifest/` 的 `manifest-overlap-before.log`、
  `manifest-overlap-verified.log` 和 `manifest-overlap-after.log`。
- `28c1bf1` 的 Windows CI 已观察到首段和清单提交，随后无丢帧断言收到 1 次队列丢帧。夹具在清单写入期间
  继续送帧，可能填满三帧队列。首个分段仍用三帧和真实共享句柄触发。分段提交后再发下一帧，并校验这帧进入最终
  文件统计。保留原有共享重试预算、帧时间、零丢帧断言和文件摘要检查。
  [Windows 断言](https://github.com/51hhh/Clippy/actions/runs/46381756689/job/141722285524)
- 调整后的用例在 Windows GNU 构建下经 Wine 连续通过 12 次，交叉严格 Clippy 和完整 Linux 门禁均通过。
  Windows 实机结果仍以原生 CI 为准。日志位于 `target/test-artifacts/slint-stage4-release-playback/windows-manifest-*.log`。
- 真实句柄释放改为与重试同步后，Windows GNU 录屏用例在隔离 Wine 连续 12 次通过，Windows GNU 严格 Clippy
  和 Linux 本地门禁 11 项均通过、0 跳过。Wine 的七项清单底层测试有四项通过，三项在 Windows 私有 ACL 断言处
  失败，须在 Windows 原生门禁核对。日志见 `target/test-artifacts/slint-windows-manifest-sync/`。
- `9b79179` 的 Windows 原生 Shared Rust tests 已通过，覆盖此前失败的真实清单共享用例。
  [三平台门禁](https://github.com/51hhh/Clippy/actions/runs/46403841576)

#### 阶段 4 · 合成录屏音频的送样节奏

**Goal** 让首帧与静止画面回归稳定验证真实的采集、编码和分段提交。

**Requirements** 两个合成源都使用 100 毫秒 PCM 块。旧夹具每 10 或 20 毫秒送入一块，
写盘停顿期间可能超过一秒队列预算。改为按当前 PCM 队列余量送样，队列满时返回空结果。
保持原始块数、PTS、五秒等待期限、首帧前的读取计数及 Stop 前的分段和文件校验。
[首帧音频规格](../specs/2026-10-02-recording-first-frame-audio.md) ·
[静止帧音频规格](../specs/2026-10-02-recording-av-idle-frontier.md)

**Acceptance Criteria** 在同一录屏编码线程的首次周期清单 `fsync` 前注入 400 毫秒延迟，对照修改前后。
新版仍完成 20 或 30 个 PCM 块，在 1 FPS 和 10 FPS 校验现有视频帧数、严格分段读取和最终音轨。
旧的一秒溢出测试、首帧错误和取消场景继续执行。本机完整门禁和 Windows 原生门禁单列。

**Out of Scope** 生产队列容量、媒体时钟、设备采集、编解码与格式。

- Ubuntu 上延后一次实际 `fsync` 后，旧二进制的 28 个相关用例有 3 个失败。首帧完成和准备中控制用例报告
  `Disconnected`，静止录屏用例明确报告 PCM `Backpressure`。与两次 Windows CI 的失败相符。
  [Windows 原生检查](https://github.com/51hhh/Clippy/actions/runs/45888608556/job/140145429889) ·
  [Windows 出包检查](https://github.com/51hhh/Clippy/actions/runs/45891508750/job/140155080516)
- 同一延迟下，改用队列余量后 28 项全部通过。包含 Windows 播放与音频特性的 Windows GNU 媒体层通过
  严格 Clippy。隔离 Wine 的 47 项通过，覆盖首帧门控、静止分段、恢复前缀、清单读写及原来的一秒溢出测试。
  将单次停顿延长到 6.25 秒时，静止录屏测试仍在原五秒期限报超时。
  原始记录位于 `target/test-artifacts/slint-stage4-windows-manifest/` 的
  `av-fixtures-linux-{before,after}-delay.log`、`av-fixtures-after-wine.log` 和
  `av-fixtures-windows-clippy.log`。延长停顿的日志为 `av-fixtures-linux-stall-negative.log`。
  同 SHA 的 Windows 原生门禁和安装包继续验收。
- 本机完整门禁首轮 9 项通过、2 项失败。继承的 NTFS3 临时目录在两个旧用例创建符号链接时返回错误 2，
  独立探针复现相同错误。使用独立 `/tmp` 目录后，源码相同的完整门禁 11 项通过、0 失败、0 跳过。
  记录为 `ci-local-manifest-pcm.log` 与 `ci-local-manifest-pcm-posix.log`。

#### 阶段 4 · 录屏异常反馈

- 隔离 X11 正式候选选择系统声时，PipeWire 提供有效的 48 kHz PCM，首个录制分段提交前中断。
  原录屏库把提前退出统一显示为采集源停止。录屏任务现在经过已有的 stop/join，显示工作线程实际错误。
- 修复后的 QA 界面从同一虚拟输出复现，显示缺少有效 SPA header metadata，会话仍为中断。
  Linux 完整本地门禁 11 项通过、0 失败、0 跳过。具体错误、截图和完整门禁日志见
  `target/test-artifacts/slint-audio-port-clock-28b031c/error-routing/`。原生 Windows/macOS 仍待同一提交验收。

#### 阶段 4 · 双轨首帧与立即停止

- 双轨混音在首个视频帧已发出放行信号、音频线程尚未调度到读取信号时立即停止，旧流程按启动取消处理，
  返回 AudioCapture(ControlDisconnected) 并中断成品。隔离门禁复现。诊断夹具延迟读取放行信号后，
  旧流程可稳定复现，改用正常停止命令后同一用例完成双轨封尾。
- 双轨 owner 等视频线程退出、启动通道已发信号或关闭后，为音频排队正常停止并等待线程返回。单独停止
  尚未放行且发送端仍活跃的音频 worker 继续取消等待。确定性回归覆盖先排队停止再读放行信号，音频仍正常结束。

#### Linux 音频时间戳提案 · 待实测和审批

- PipeWire 1.6.2 的虚拟系统输出持续播放 620 Hz 时，产品采集路径连上明确目标，首包缺少 SPA 帧头并中止。
  使用同一输出的 `object.serial` 比较格式协商后请求帧头、连接和格式协商时都请求帧头。两种方式各收到
  24 个 512 帧的 PCM 缓冲，`n_metas` 均为 0。提前请求帧头无法让该来源满足已批准合同。
  见 `target/test-artifacts/slint-stage4-playback/active-recording-source-targeted.log` 和 `spa-audio-header-target-serial.log`。
- 可单独验证的替代方案是结合每缓冲区的 graph cycle time 和图时钟延迟推导首个 PCM sample 时刻。
  24 个缓冲区的 cycle time 都有效递增。仍须在明确的声画标记上测首样本偏差、重采样、回压、暂停和断流，
  并核对旧 PipeWire 的运行时 ABI。符合现有同步门槛后可扩展支持不交付帧头的设备。变更时间戳合同前需审批。
  [PipeWire 每缓冲区时间](https://docs.pipewire.org/structpw__buffer.html) · [图时钟](https://docs.pipewire.org/structpw__time.html)
- 在独立 PipeWire 1.6.2 会话用带样本编号的 DSP 信号，分别走常规输出 monitor 和 loopback 麦克风。
  两个端点的 F32LE 双声道缓冲都收到了连续 PCM。默认协商和 `NO_CONVERT` 各匹配 80 个缓冲，
  均无 `SPA_META_Header`。按同一序列号运行产品原生采集入口，两路都建立连接并在读取时以缺帧头中止。
- 48 kHz 下，扣除 `pw_time.delay` 与 converter 缓存后，两路相对于 DSP 标记的图周期仍晚约
  21.333 ms（512 帧 quantum）和 42.667 ms（1024 帧 quantum）。只阻塞一次 55 ms 的采集主循环，
  两路各出现一次可由样本编号确认的间断。偏差以生成信号的图周期为基准，实际声卡的端点延迟仍待测量。
- PipeWire 0.3.48 头文件的 `pw_buffer` 没有 `time`，逐缓冲区字段从 1.0.5 起提供。当前结果还不足以用
  图周期和 `delay` 恢复首样本采集时刻。下一候选应在采集端点取得和缓冲绑定的源时间，复验两路边界、量子
  和采样率切换、暂停回压与长时漂移，再评估能否覆盖旧 ABI。
  [PipeWire 0.3.48 头文件](https://github.com/PipeWire/pipewire/blob/0.3.48/src/pipewire/stream.h#L176) ·
  [PipeWire 1.6.2 头文件](https://github.com/PipeWire/pipewire/blob/1.6.2/src/pipewire/stream.h#L273)
- 日志位于 `target/test-artifacts/slint-stage4-audio-clock/clock-final.Xu5hxk/`，包含
  `matched-clock.log`、`production-sink.log`、`production-source.log` 和各端点的采集明细。
- 在本机 PipeWire 1.6.2 默认 ALSA 扬声器 monitor 和数字麦克风上，格式协商后请求帧头及提前请求各取 24 个
  缓冲，四组均未收到 `SPA_META_Header`。两个端点保持静音，探针只读取缓冲元数据。相同端点用产品采集入口
  连接后均因缺帧头停止。本机硬件的复现日志见 `target/test-artifacts/slint-stage4-physical-audio.V4cdyoVT/`。
- 同机在 `SPA_PARAM_Buffers` 中显式要求帧头类型，协商成功，四组各收到 24 个缓冲，帧头仍为空。原始记录见
  同目录的 `required-*-*.log`。继续评估能绑定源样本的时钟路径，沿用现有同步验收门槛。
  [PipeWire 缓冲参数](https://docs.pipewire.org/group__spa__param.html)
- 用两个实时 `pw_filter` 客户端绕开采集侧的 `pw_stream` 转换器。同一隔离会话下按 PCM 样本编号匹配
  直连、虚拟输出 monitor 和 loopback 麦克风。512、1024 两档各路径匹配 72 组双声道包。直连源用
  同一图时钟填写正数 PTS 和样本序号，接收端的帧头已分配，六组的 PTS 和序号仍为零。
- 直连样本跨客户端的图周期差为零。monitor 和 loopback 麦克风分别晚 512、1024 个采样周期，
  对应 10.667、21.333 ms。两路接收端的图时钟和端口报告延迟均为零，无法从这些字段恢复源时间。
  实验和核对脚本见 `target/test-artifacts/slint-stage4-dsp-clock.0gMGdA/` 的 `dsp-clock.c`、
  `run.sh`、`check-clock.py` 和 `sample-match.log`。后续评估能随 PCM 保留源时间的端点；
  正式采集继续使用已批准的时间戳合同。
  [PipeWire ALSA 源端时间戳](https://github.com/PipeWire/pipewire/blob/1.6.2/spa/plugins/alsa/alsa-pcm.c#L3161-L3165)
- 将同一实验改为单端口直连，协商 48 kHz 双声道交错 F32LE。发送端和接收端在同一图周期，
  512 和 1024 两档各有 72 个双声道包，首尾样本编号完全匹配。发送端的 144 个 PTS 均为实际图时间，
  接收端已分配的帧头 PTS 和序号仍全为零。直连结果见
  `target/test-artifacts/slint-stage4-raw-audio-clock.FI1YOT/sample-match.log` 及同目录的双端原始采样。
- DSP 和交错 PCM 直连均复现元数据未传递。客户端端口格式实验收束到这里，后续优先验证能随样本交付原生时间
  的源端。如果需要采用服务器的样本索引，先用有声画标记的设备验证索引与源时间的映射，再提时间合同变更。
- 在隔离 PipeWire-Pulse 1.6.2 会话，系统 monitor 和虚拟麦克风均协商 48 kHz 双声道 F32LE。
  512 和 1024 两档缓冲分别在正常读取与暂停读取 55 ms 时采集，每组逐样本匹配 80 个包。
  4,770 个服务端快照的写入索引可对应到捕获样本；以查询时间扣除报告的源延迟并加回 monitor 延迟，
  同一索引的估计时刻在 512 档相差最多 10.4 ms，1024 档相差最多 20.7 ms。两档报告的延迟修正均为零。
  样本索引保留顺序，查询时间随请求变化。后续验证从实际源端随缓冲取得原生时钟。
  原始日志和核对脚本位于 `target/test-artifacts/slint-stage4-pulse-source-clock.koToRx/`。
  [PipeWire-Pulse 记录延迟回复](https://github.com/PipeWire/pipewire/blob/1.6.2/src/modules/module-protocol-pulse/pulse-server.c#L2130-L2143)
- 在连接期间核对 48 kHz 交错 PCM 两端的内存映射。512 帧和 1024 帧两档各匹配 72 个包，采样编号与图周期一致。
  发送端的 PCM 与帧头映射到同一个文件，接收侧两者位于匿名映射。144 个接收包的帧头均存在，PTS
  仍为零。下一步追踪两端之间的缓冲交付位置，优先找能保留源时钟的端点。此实验只覆盖合成直连，暂未修改
  录制的时间戳合同。日志与脚本位于 `target/test-artifacts/slint-stage4-audio-buffer-origin.uXs8bQjT/`。
- PipeWire 1.6.2 的本地输入端为 raw PCM 协商了独立的混音输出缓冲。常规复制路径交付 PCM 与 chunk，
  单一输入只有在动态缓冲路径才会引用原始 `spa_buffer`。仅在合成测试的接收进程旁路该混音器后，
  512 和 1024 帧各 72 个包的 PCM、PTS、序号、映射文件和偏移均与发送侧一致。
  [输入端混音配置](https://github.com/PipeWire/pipewire/blob/1.6.2/src/pipewire/impl-port.c#L2059-L2065) ·
  [raw PCM 混音输出](https://github.com/PipeWire/pipewire/blob/1.6.2/spa/plugins/audiomixer/audiomixer.c#L860-L875)
- 在隔离会话用常规虚拟系统输出 monitor 和 loopback 麦克风对照接收端旁路。512 帧时四组各收到 24 个缓冲，
  帧头仍为零份。1024 帧的探针在本组实验中提前退出，未取得端点结果。旁路可以保留直连源交付的帧头，
  产品仍需解决标准端点的源时间戳。证据在 `target/test-artifacts/slint-stage4-pw-local-mixer.RVX42zsU/` 与
  `target/test-artifacts/slint-stage4-pw-stock-endpoints.nolfDK0g/`。

#### Linux 录屏 · 缓冲时钟与交付样本对照

- 在 PipeWire 1.6.2 的独立会话，用 48 kHz 双声道逐样本编号信号同时对照源、输出监听端、虚拟麦克风
  输出和原生 F32LE 采集流。直接读取两路端口的 DSP 对照路径使用各自的图周期时刻。四组稳定运行
  共匹配 3,096 个采集缓冲，均没有 `SPA_META_Header`。将 `pw_buffer.time` 按同周期报告的
  `pw_time.delay` 修正后，与同一编号在端口交付时的参考相差 0–1 ns。
- 512 和 1024 帧时，作为图驱动的系统输出监听端分别比信号发生端晚 10.667 和 21.333 毫秒。
  改为跟随时钟后这段偏差消失。在虚拟麦克风和非驱动输出的异步采集链接上多出一个缓冲周期，
  由 `pw_time.delay` 报告。启用实时采集的诊断组消除了这一周期。真实扬声器及麦克风到端点的
  硬件偏差仍需实测。
- 限时阻塞采集主循环 55 毫秒并切换 512、1024、512 帧，剩余 659 组仍能对应端口交付时刻。
  两路样本编号均可见空洞，包含各自一次 2,048 帧缺失。校验只覆盖该组未丢的缓冲。
  [PipeWire 缓冲入队时钟](https://github.com/PipeWire/pipewire/blob/1.6.2/src/pipewire/stream.c#L1018-L1044) ·
  [管线延迟报告](https://github.com/PipeWire/pipewire/blob/1.6.2/src/pipewire/stream.c#L2305-L2335)
- 临时隔离 Slint 使用同一周期的缓冲时钟和延迟，保留现有 PCM 校验、共享时间和分段路径。
  基线 `28b031c` 的系统声录制在首份提交前中断。同场景的原型录出 5.11 秒系统声和 7.11 秒双源混音。
  读回的混音文件包含 880 Hz 系统声和 1480 Hz 虚拟麦克风。计划 30 分钟的混音原型在约 45 秒中断，
  测试未写出首个 60 秒分段。复测确认录屏库显示混音输入区间重叠。
  两个 512 帧缓冲的映射边界可复现该错误。起点 10,417 和 10,677,083 ns 满足整数纳秒的原生长度门槛，
  分别映射到公共采样格的第 1 和 512 帧，第二块应从第 513 帧开始。

- 第二个隔离原型从第一个缓冲把原生采样位置锚定到 48 kHz 公共网格，后续按实际采样位置前进，保留
  已有的重叠、倒退和缺样检查。显示和两路声音使用独立的虚拟端口，截图工具栏实际开始录制。
  约 16 分 45 秒后，麦克风的 PipeWire PTS 被判定倒退，会话中断并保留 16 个整分钟分段。
  人为阻塞读取和切换量子只复现了缺样。单独改变虚拟源端延迟声明的探针未连上直接采集端口，
  后续应在对应缓冲记录原始时刻、样本位置、端口延迟和图驱动标志，复现这次时钟异常。
- 用录屏库实际恢复并导出保留的 960 秒。恢复输出的 14,400 个 VP9 包与源分段逐包一致，
  解码得到 46,080,000 个 PCM 帧，导出文件摘要与恢复成品相同。经播放器定位后更换系统音频流，
  关闭窗口时释放输出。恢复使用现有的 Opus 连续重编码合同。
  [恢复规格](../specs/2026-09-22-recording-av-recovery.md)
- 按 4 秒一次的画面和音频标记检查恢复产物。系统声有 240 对，虚拟麦克风有 239 对。
  开头、中段、结尾各一分钟的两路偏差中位数均为 38.5 毫秒，首末差为 0 毫秒。
  单次偏差为 −28.5 到 38.5 毫秒，使用 15 fps 的画面采样。140×100 的隔离 X11 录制中，
  应用 PSS 峰值 68.87 MiB，平均 CPU 为单核的 4.45%。实体音源和 30 分钟验收保留。
- 另外实际测试了暂停继续、短片原生回放，以及首段提交后移除指定虚拟麦克风。后者中断录制，
  释放两条采集链接，源分段摘要保持一致，原生录屏库可恢复、导出和播放。
- Ubuntu 22.04 的 PipeWire 0.3.48 实际建立了两条 48 kHz F32LE 实时原生流。输出监听端 256 个缓冲，
  虚拟麦克风 258 个缓冲。实时回调内的 `pw_stream_get_time` 经图延迟修正后与独立 DSP 参考误差为 0 ns。
  两条流均未得到 SPA 帧头。该探针使用旧 API，Slint 实时采集桥接和实体设备另验。
- Ubuntu 22.04 的 0.3.48 与 Ubuntu 24.04 的 1.0.5 分别核对了 1,530 和 1,529 个重采样缓冲。
  两版把 `SPA_IO_RateMatch.delay` 按图的采样率换算后，44.1 kHz 最大绝对误差约 21 µs，96 kHz 小于
  0.33 µs。96 kHz 误用目标流 48 kHz 的单位会多减约 625 µs。新版采集端已换成流的单位并报告小数延迟，
  实现需绑定运行时合同。 [0.3.48 重采样源代码](https://github.com/PipeWire/pipewire/blob/0.3.48/spa/plugins/audioconvert/resample.c#L373-L389) · [1.4.0 采集端换算](https://github.com/PipeWire/pipewire/blob/1.4.0/spa/plugins/audioconvert/audioconvert.c#L2038-L2074)
- PipeWire 1.6.2 的实时重采样对照把 44.1 和 96 kHz 图转换到 48 kHz。匹配 2,655 组样本。
  加入 `SPA_IO_RateMatch.delay_frac` 后，96 kHz 组的最大绝对误差由 11.068 降至 0.651 微秒，
  44.1 kHz 组由 25.439 降至 15.660 微秒。在已测路径上仍需专门处理 44.1 kHz 的采样格落点。
  [PipeWire RateMatch 时钟](https://docs.pipewire.org/devel/structspa__io__rate__match.html)
- 在另一个隔离混音会话短暂停用虚拟麦克风的供给端，采集图驱动由 51 切换至 30。相邻两个 512 帧
  缓冲的本流 `ticks` 相同，校正 PTS 相差 8,084,913 ns，重叠约 2.582 ms。现有边界中断会话并显示
  packet 重叠。另一轮主动切换图量子触发格式清除，按现有边界中断。两次是受控扰动，前一轮自然长录的
  时间倒退仍缺逐包证据。原始字段见 `clock-trace/driver-transition.json` 和两个会话日志。
- 带逐包诊断的 Slint 原型在隔离 X11 同时录入 880 Hz 系统声和 1480 Hz 虚拟麦克风，生成 **1,808.095 秒**
  成品和 31 个分段。逐个验证字节长度和 SHA-256，成品与分段的 27,122 个 VP9 包逐包一致，解码得到
  86,788,539 个 PCM 帧。两路采集分别收到 169,510 和 169,509 个缓冲，时钟校验报告零缺样，清单记录零视频丢帧。
- 分别匹配 452 个系统声和 451 个麦克风声画标记。两路首分钟、中段、末分钟的偏差中位数均为 −6.5 ms，
  首末中位数差为 0 ms。单次偏差范围为 −6.5 至 60.0 ms，画面以 15 fps 采集。140×100 选区的应用 PSS
  峰值为 68.55 MiB，平均 CPU 为单核的 4.64%。实体设备与图驱动切换仍按原门槛验收。
- 原长录夹具在点击停止后把正常的 `finalizing` 中间态判成失败。录屏库显示完成，独立读取最终清单、
  分段和成品完成上述复核。夹具修正为停止后等待该中间态，12 秒实跑完成，状态用例同时验证中断仍会失败。
  证据见 `clock-trace/long-run/` 与 `clock-trace/finalizing-recheck/`。

**Proposal**

- **原约束缺陷** 标准音源路径能交付完整 PCM，缺少随缓冲区传播的 SPA 帧头。当前合同因无法确认首样本
  的时间而中止采集。
- **替代方案** 对照端口交付时间，评估每个缓冲区可验证的图时钟与延迟修正，或者同周期的实时端口时钟。
  把缓冲、采样位置和该次延迟一起采集，单独处理重采样、真实缺样、图驱动切换和暂停。用
  PipeWire 0.3.48 实测候选接口，并测实体音源及 30 分钟声画同步后再审议规格。
- **预期收益** 标准输出监听和麦克风可在不依赖 SPA 帧头时交付具备可核对时间的 PCM，
  继续沿用已有的中断、恢复和时间边界。现有正式代码使用已批准的帧头时间戳。
- 探针、逐样本匹配、产物及失败记录见 `target/test-artifacts/slint-audio-port-clock-28b031c/`。

#### Linux 录屏 · 实时取时和首次格式协商

- 私有原型在 PipeWire 数据循环调用旧 ABI 的 `pw_stream_get_time`。实时回调和控制回调使用独立状态。
  PCM 写入预分配槽，控制线程完成解码、时间归一化和分块。待交接的 PCM 和归一化队列共用八块额度。
  12 项 Linux 音频定向测试通过，另外两个需要实体设备的用例保持显式忽略。
- `d346eacd` 原型在 PipeWire 1.6.2 保存 16.084 秒双路混音，对比分段和成品的 242 个视频包及
  772,046 个 PCM 帧。暂停约 2.36 秒后继续，录屏库可播放、定位和关窗释放。移除指定的虚拟麦克风后
  释放两路连接，成功恢复和导出已提交的 60 秒，核对 900 帧、2,880,000 个 PCM 帧和文件摘要。
- Ubuntu 22.04 的 PipeWire 0.3.48 与 WirePlumber 0.4.8 同代组合，在首次合法格式前会把本次端口复位为空。
  同一原生虚拟麦克风音频图下，原型遇到空通知提前退出。等待首次有效格式的原型 `8330adac` 保存了
  12.100 秒，解码出 182 个视频帧和 580,801 个 PCM 帧，两个音源各匹配三次声画标记。
  旧版 PulseAudio remap 夹具也遇到无可用节点，原生 `pw-loopback` 夹具使用同一个旧守护进程和原生客户端库。
- 正式初始化只在首个有效格式前继续等待，协商完成后的清除仍按流失败处理。实时取时留在隔离版，
  继续验收旧版和新版的长测、重采样及实体设备。证据见 `target/test-artifacts/slint-audio-rt-d346eacd/`。
- 初始化修复的 Linux 本地完整门禁为 11 通过、0 失败、0 跳过。用宿主构建的 QA 调试程序加载旧版运行库时，
  录屏设备枚举中的 PipeWire core done 回调触发 libspa 异步序号断言，并在协商前退出。
  证据为同目录的 `initial-format-ci-local.log`、`old-runtime/approved-debug/application.log`。
- 原生回调探针确认 0.3.48 在匹配的 core 同步完成之前还发出对象 31 的裸序号 0。1.6.2 只有带异步位的
  core 完成事件。vendored libspa 接受该有效序号，归一化为原有异步表示，独立库测试 6 项通过。
- `c1b3559` 优化版与修复序号后的 QA 调试版在隔离 0.3.48 都进入原有帧头校验，能显示缺少 SPA metadata
  的具体错误。序号修复的 Linux 本地完整门禁 11 通过、0 失败、0 跳过。详细记录见 `old-runtime/core-done/`。
- 隔离 1.6.2 上的实时取时原型 `d346eacd` 完成双源 **1,808.116 秒**。停止依次进入 `recording`、
  `finalizing` 和 `complete`。31 个分段逐个验证长度和 SHA-256，成品与分段的 27,122 个 VP9 包一致，
  解码出 86,789,555 个 PCM 帧，时钟报告两路没有缺样。系统声与虚拟麦克风的首末分钟音画偏差中位数均为
  18.5 ms，首末差为 0 ms。单次偏差在 −48.5 到 18.5 ms。证据在 `endurance/`。
- 0.3.48 的原生虚拟源已通过暂停、继续、定位回放和关窗回收。独立的重采样回归夹具保留了 0.3.48、
  1.0.5、1.6.2 在 44.1 和 96 kHz 下的逐包数据。44.1 kHz 的估算时刻相对连续 PCM 计数会摆动约一个
  输出采样，独立标记仍连续。移除一整个缓冲的对照中，图时钟步进加倍，标记差对应被移除的实际帧数。
  这批数据供后续样本连续性回归，见 `old-runtime/pause/` 和 `resampling/`。
- 本机 Release 实验二进制 `8330adac` 加载 0.3.48 客户端库，连接同版守护进程与 WirePlumber 0.4.8。
  在隔离 X11 以 48 kHz 和 512 帧图周期录入两个虚拟音源，完成 **1,808.159 秒**。31 个分段的长度和
  SHA-256 与清单一致，最终文件含相同的 27,123 个 VP9 包及 86,791,630 个解码 PCM 帧。清单记录零视频
  丢帧，两路时钟各报告零缺样。系统声配对 452 个标记，麦克风配对 451 个。两路首末分钟音画偏差的
  中位数均为 28.5 ms，首末差为 0 ms。末个画面标记的麦克风对应时刻在文件结束之后。
- FFmpeg 完整解码时报过 Opus 包头错误。显式开启 `-xerror` 复跑退出码为 0，独立 libopus 核对
  90,409 个包头均有效，实际样本总数与清单一致。成品、分段、日志和测量结果见 `old-runtime/endurance/`。
- 用三版 PipeWire 额外记录同周期的 I/O 区域。稳定段包含两条流、两种图采样率合计 5,689 个缓冲。实时
  `pw_time.now` 与 `SPA_IO_Position.clock.nsec` 一致，图周期为 512，图位置与流 ticks 的差在各流内
  恒定。Rust 回放用实际样本数约束重采样的分数相位。对 5,665 个独立丢包场景，5,662 个恢复到准确的
  缺样数，另 3 个早期场景保留错误，等待更多缓冲才能区分相差一个采样的两个候选。回放与四项定向测试见
  `resampling/positioned/`。应用端实验仍需实际录制和暂停验证。

#### Linux 录屏 · 应用内重采样与首包

- 在同一 X11 夹具上，旧原型在 44.1 和 96 kHz 图采样率报告无法处理该速率。接入稳态相位计算后，四组
  双源试验推进到首包校验。0.3.48 在两档分别交付 527、226 帧，1.6.2 分别交付 528、229 帧，少于后续
  完整周期的 557/558、256 帧。现代端点首包也出现 `SPA_CHUNK_FLAG_EMPTY`。证据见 `strict/`。
- PipeWire 原生重采样器初始化时仅预填部分滤波器历史。隔离实现只在会话起点或已确认的暂停后允许与
  报告延迟相符的短周期。首包保留已交付的 PCM，末边界锚定下一图周期。稳态按真实帧数和图位置计数，
  图驱动、时钟偏移或图延迟改变时明确中断。0.3.48 的延迟按图采样率换算，1.6.2 使用目标流采样率
  和小数延迟。包含首包与缺样边界的纯 Rust 定向测试 5 项通过。
  [重采样器初始化](https://github.com/PipeWire/pipewire/blob/1.6.2/spa/plugins/audioconvert/resample-native.c#L397-L413)
- 实验二进制 `39a8b9e8` 在 0.3.48 和 1.6.2 上分别完成 44.1、96、48 kHz 共六次录制。每份约 12.08–12.11 秒，
  均为 48 kHz 双声道成品。核对分段、成品 VP9 包和解码 PCM 数一致，两路时钟均报告零缺样，清单记录零视频
  丢帧。四组重采样的两条流都各识别出一个短首包，48 kHz 两组均没有短首包。按 15 fps 标记配对后，两路
  音画偏差中位数落在 −28.5 至 28.5 ms。记录在 `recording/`。
- 两版的两个重采样档都完成暂停约 2.357 秒、继续后停止。四份成品为 8.871–8.913 秒。录屏库实际播放、
  跳转和关窗，确认释放音频输出，两路样本计数把约 112,570–113,127 帧记录为暂停间隔。证据见 `pause/`。
- FFmpeg 8.0.1 全量读包时在 EOF 打印同一条 Opus 包头错误，其自身生成的 WebM 对照也复现。只读取
  Clippy 长录前三秒未出现该提示。工具日志、对照文件、上述实验源码和录屏均位于
  `target/test-artifacts/slint-audio-rt-d346eacd/resampling/application/`。
- 同一实验二进制 `39a8b9e8` 在隔离 X11 用 0.3.48 客户端和守护进程、WirePlumber 0.4.8 运行
  44.1 kHz 图到 48 kHz 双声道的长测，完成 **1,800.103 秒**。31 个分段均验证长度和 SHA-256，
  成品与源分段的 27,002 个 VP9 包逐个一致，解码出 86,404,945 个 PCM 帧。两路各交付 155,048 个缓冲，
  时钟检查零缺样，清单记录零视频丢帧。
- 系统声和麦克风分别配对 450、449 个标记。两路首末分钟的音画偏差中位数均为 −6.5 ms，
  首末差为 0 ms。中段中位数为 60 ms，观测值分布在 −6.5 和 60 ms 两个取值，间隔约一帧
  15 fps 视频。原始标记、文件和校验位于
  `target/test-artifacts/slint-audio-rt-d346eacd/resampling/endurance-jammy-44100/`。
  实体设备的同步声画长录继续验收，取时规范仍待审批。

#### Linux 录屏 · 实体时钟与图连续性

- 在本机 PipeWire 1.6.2，正式 SPA 采集库的默认扬声器监听和数字麦克风均因缺少有效帧头中止。
  旧实时取时原型连接这两个明确的 ALSA 端点后，分别在 219、162 个缓冲后误判为区间重叠。
  对照故障前各 32 个缓冲，帧数为 512，修正后的采样位置连续。末个原始图时刻分别比用
  上个缓冲纳秒时刻推算的区间末端早 117 和 106 ns。原始日志在 `devices/approved/` 和 `devices/initial/`。
- 隔离原型对所有速率验证实时缓冲和图位置属于同一个周期。48 kHz 区间按实际采样位置和帧数推导，
  图时间用于锚定与检查倒退。图驱动、位置偏移、延迟或时钟连续性变化时中止。用户确认暂停恢复后，
  可在新周期重建锚点，同时校验已交付样本末端。定向 Rust 用例 18 项通过，两项默认实体设备用例
  另行实跑通过。回归覆盖 106 ns 的估算抖动、真实缺一个 512 帧周期及驱动切换。
- 用同一媒体库连接实体扬声器监听和数字麦克风，暂停前后各取 30 秒。两路的采集与控制边界验证通过。
  扬声器监听交付 2,874,880 帧，麦克风交付 2,880,000 帧。两路在活动区间均无缺样或重叠，停止后四条
  采集链接释放。诊断只记录元数据。另从 `/proc/asound` 每端读到 121 组 ALSA 时间戳与硬件指针。
  约 60.045 秒内两个 48 kHz PCM 硬件指针均前进 2,882,160 帧。该证据确认实体设备与时钟连续性，
  实体声画标记、独立音频时钟设备和 30 分钟实际录制继续验收。
  [ALSA 时钟字段](https://docs.kernel.org/sound/designs/timestamping.html)
- Release 实验二进制 `8c01f0cf` 在 0.3.48 和 1.6.2 分别通过 44.1、48、96 kHz 的六份双源成品核验。
  旧版 48 kHz 和新版 44.1 kHz 再通过暂停续录、定位播放和关窗释放音频流。
- 隔离 1.6.2 在写出首个 60 秒分段后，短时停用虚拟麦克风供给端。检测到采集图驱动由 51 切到 30，
  会话中止并保留该分段。录屏库恢复和导出后，导出与恢复文件摘要相同，逐包核对 900 个 VP9 包及
  2,880,000 个解码 PCM 帧，原片仍可播放、定位和关窗。证据位于
  `target/test-artifacts/slint-audio-rt-d346eacd/physical-clock/`。取时变更仍处于隔离验证与审批阶段。

#### Linux 录屏 · 帧头优先的双取时原型

- 隔离 Release 二进制的 SHA-256 前缀为 `e5be3d3f`。流逐次校验 SPA 帧头，具备有效 PTS 时沿用原有映射，
  缺少帧头时才使用已验证的 PipeWire 图时钟。畸形、重复或无效帧头仍会中止。每条流在首个有效缓冲固定
  取时来源，暂停恢复后也不切换来源。23 项定向用例和严格 Clippy 通过，两项默认实体设备用例另行实跑通过。
  有效帧头分支通过原始 SPA 缓冲夹具验证。本机测过的两个实体端点均走图时钟分支。
- 隔离 0.3.48 和 1.6.2 分别通过 44.1、48、96 kHz 的六份双源混音成品校验，均无视频丢帧或音频缺样。
  暂停 2.358 秒后续录，核对成品为 8.915 秒。录屏库定位时切换了原生播放流，关闭后释放。
- 两次独立虚拟路由演练分别只录系统声和麦克风输入，成品各配对三个声画标记。实验源码与日志归档于
  `target/test-artifacts/slint-audio-rt-d346eacd/timestamp-modes/`。正式采集继续要求有效 SPA 帧头。
  取时规范变更和 30 分钟实体设备声画验收均待完成。

### 阶段 5 · PP-OCRv6 small 离线探针

- `oar-ocr 0.7.0` 解出了不兼容的 ORT 和 core 版本，先后在会话创建和四点框裁切处编译失败。
  本次用 `oar-ocr 0.11.0` 和它明确绑定的 `ort 2.0.0-rc.15` 构建。只启用需要的 Rust 特性，
  固定两个 ONNX 模型和字典。显式加载本地 ONNX Runtime 1.24.2 的 CPU 库，将同一环境交给 OAR 的会话。
  PP-OCRv6 small 预设直接读取本地文件并返回四点框、文字和置信度。
  [固定模型来源](../../../apps/legacy-tauri/native/ocr-sidecar/setup_models.py) · [ONNX Runtime 1.24.2](https://pypi.org/project/onnxruntime/1.24.2/)
- 用仓库的 `compressed-status`（900×210）与 `long-document`（1000×2400）各跑 3 次两种配置。
  沿用旧 OCR 的 2 个算子内线程、1 个算子间线程、顺序执行和关闭自旋。两种配置在 IoU 0.5 下都匹配了
  3/3 和 30/30 行，四点框落在源图内。匹配行的文字分别有 6/72 和 28/1,035 个字符编辑。

  | 每种配置 3 个独立进程 | OAR 默认配置 | 固定旧 OCR 线程参数 |
  | --- | ---: | ---: |
  | 加载模型 | 164–241 ms | 80–86 ms |
  | 对压缩状态图识别 | 356–510 ms | 109–126 ms |
  | 对长文档识别 | 1,355–1,433 ms | 1,013–1,050 ms |
  | 两张图与进程启动合计 | 1.98–2.08 s | 1.24–1.30 s |
  | 进程峰值 RSS | 293.6–295.6 MiB | 289.7–290.8 MiB |

- 固定线程参数作为接入主线的基准。当前记录位于
  `target/test-artifacts/slint-stage5-ocr/`，核对 `ort-probe/thread-probe-summary.json`、
  `ort-probe/corpus-smoke-assessment.json` 及 `runtime/runtime.sha256`。

### 阶段 5 · Slint 接入离线识别进程

- `apps/ocr-worker` 独立构建。Linux QA 可用 `cargo build --locked --release --manifest-path apps/ocr-worker/Cargo.toml`
  生成 `clippy-ocr-worker`。把它与 ONNX Runtime 1.24.2 的 CPU 库放到同一目录，把探针固定的 det、rec 和字典放进
  `models/`，用 `CLIPPY_QA_OCR_DIR` 指向此绝对目录。独立进程校验三份资源摘要，在没有 Python 的路径环境下
  同一 PID 依次返回 `compressed-status` 的 3 行和 `long-document` 的 30 行。损坏资源会给出摘要错误。
- 隔离 X11 的 100% 和 125% 缩放均验证历史预览和全尺寸窗共用模型，点击原图行框得到 `CPU 23.7% RAM 1,024 MB`。
  本地翻译服务仅收到该行，译文覆盖定位正确。测试覆盖关闭渲染窗、切图、缺少模型、空闲 10 秒退出、同图缓存和应用退出。
  队列测试覆盖取消一个等待者及上次任务仍在回收时重试同一张图。
- 两轮冷托盘总 PSS 为 32.8–33.3 MiB，识字后为 466.6–467.5 MiB。子进程退出、界面关闭后为 200.6–201.4 MiB，
  下降约 266 MiB。数据来自隔离桌面的 QA 构建。正式渲染器选择和五次真实桌面空闲验收仍按发布门槛执行。
- 真实 worker 跑完五套固定语料共 23 张。旋转集的 4 个行框均命中，180° 和 270° 文本误识别。UI 压力集的
  空白 F1 为 0.559，英文空格集为 0.717，浏览器 UI 集的行框 Hmean 为 0.856。当前结果保留逐行坐标，段落与阅读顺序
  待补。用固定模型对照这些质量和冷热延迟，再定正式包资源布局。
- Linux 本地完整门禁 11 项通过、0 项失败、0 项跳过。独立 worker 通过测试及严格 Clippy，Windows GNU 交叉检查
  覆盖 Slint 主程序。Windows/macOS 原生 worker 和安装测试待跑。当前本机构建的 worker 需要 `GLIBC_2.43`，Ubuntu
  22.04 包需用目标环境重建。证据位于 `target/test-artifacts/slint-stage5-ocr/`，包括 `ci-local-native-ocr.log`、
  `worker-tests-final.log`、`worker-clippy-final.log`、`worker-corpus/*-report.json` 和 `slint-native-ocr-x11-selection-*.log`。

### 阶段 5 · 行方向识别和质量对照

- 原生 QA bundle 增加固定的 `models/line-orientation.onnx`（约 1 MiB），来源和摘要与旧版公开模型一致。
  使用 OAR 的检测、透视裁切、PP-LCNet 行分类和识别适配器。分类以 0.8 分为倒置翻转门限，识别批次最多四行，
  只校正送入识别器的裁片。OAR 的整页识别投票需要至少三个方向一致的框，行分类可处理单行截图和局部旋转。
  [方向模型源与摘要](../../../apps/legacy-tauri/native/ocr-sidecar/setup_models.py#L16)
- 同一 worker 跑完 23 张固定语料。四向集的原始 CER 从 34.38% 降为 0%，四张图的文字全部正确且四点坐标与修复前
  逐点相同。其余 19 张的输出文字、行序和坐标逐项一致。完整 Linux 门禁 11/0/0，独立 worker 通过测试和严格 Clippy。
  隔离 X11 在 100% 和 125% 下复测了 OCR 子进程复用与释放、行框复制和单行翻译。另在 125% 点选 270° 竖框，
  复制得到完整文字 `方向 OCR 90° SN-A1`。
- 同机各 12 次交错测量，压缩状态图冷启动到响应 P95 为 297→299 ms，热态 P50 为 104→103 ms，热态 P95 为
  127→157 ms。长文档热态 P95 为 1,093→1,196 ms。长文档回包时的 worker PSS 中位数为 412→430 MiB，
  此对照在两个模型进程同时驻留时采样。实体屏幕和正式包的启动、峰值及回落继续单独验证。
- 英文复识别在六张专项图中多补回一个空格，空白 F1 从 0.717 到 0.741，非空白相同。浏览器 UI 四张样本一次遍历的
  P95 由约 1.13 s 增到 1.85 s。全量使用背景展平时，UI 压力集的非空白错误从 2 增到 4。通用识别仍使用原预处理。
  几何切列对照能消除双栏样本的倒置，但浏览器 UI 集从 15 增到 24 处倒置，段落继续按列证据和逐场景指标评估。
- 原始证据在 `target/test-artifacts/slint-stage5-quality/`，包括 `final-orientation/*-report.json`、
  `orientation-benchmark.json`、`stages-english.log`、`flatten.log`、`layout-probe.log`、
  `slint-native-ocr-x11-*.log`、`rotated-x11-125-final.log` 和 `ci-local-orientation.log`。

### 阶段 5 · 多栏、段落和译文回填

- 维持 worker 原始四点框，通过共享视觉层按基线组织行，先识别横跨各栏的页眉和密集表格，再判断正文分栏，最后
  沿正常行距合并。四点框与文字保留原始值。Rust 排版对接真实 worker 的 23 张输出，混合语料倒置从 1/11 降为 0/11，
  浏览器 UI 从 15/832 降为 14/832，后者的去空白 CER 从 15.11% 降为 8.37%。差异来自阅读顺序，检测结果相同。
- 100% 和 125% 的隔离 X11 使用一张双栏图与本机翻译服务。左栏点框仅提交被点中的一行，侧栏点段落则提交按序
  拼接的三行。正常短译文在原图框中显示。四十个宽字母和较长段译文在文字区可完整复制，原图保留源字。
  侧栏卡片按最多三行原文和三行译文测高，完整文字在下面可滚动的文字区。两种缩放下都可点击关闭按钮。
- 英文空格仍用固定语料考察更低开销的方案。旋转后的多栏阅读和不规则表格继续纳入后续语料。当前证据在
  `target/test-artifacts/slint-stage5-quality/` 的 `final-layout/*-report.json`、`layout-tests.log`、
  `paragraph-final-*.log` 及 `layout-paragraph-translated-125.png`。最终 Linux 本地门禁 11 项通过、0 失败、
  0 跳过，见 `ci-local-layout-final.log`。

### 阶段 5 · 安装包资源初查

- PyPI 的 ONNX Runtime 1.24.2 Windows x64 CPU wheel 已按发布摘要核对，包含主 DLL、共享 provider DLL、MIT 许可
  和第三方声明。PE 导入表要求 `MSVCP140` 和 `VCRUNTIME140` 系列组件，需在无开发环境的 Windows 安装中验证。
  同版本 macOS wheel 仅有标注 macOS 14.0+ 的 ARM64 文件。Intel 以及更早版本需另验原生发布资产或源码构建，
  部署目标继续按既有合同。 [运行库发布文件](https://pypi.org/project/onnxruntime/1.24.2/#files)
- `x86_64-pc-windows-gnu` 独立 worker 已成功交叉构建。隔离 Wine 从旁边的 CPU DLL 和文件摘要固定的模型启动，
  通过四张旋转样图的文字、请求编号及原图坐标检查。证据位于 `target/test-artifacts/slint-stage5-ocr-package/windows/`
  的 `cross-build.log` 和 `wine-smoke.log`。正式 Windows 安装包和干净 Windows 实机仍待验证。

### 阶段 5 · 随包离线识别接入结果

- QA 和正式打包共用资源准备脚本。模型和字典固定来源与摘要，附 worker、ORT CPU 库和许可。Linux 从
  `usr/lib/<应用名>/ocr` 读取，Windows 从程序旁的 `ocr` 读取，macOS 从 `Contents/Resources/ocr` 读取。
  已显式配置的增强引擎继续生效。包内资源有独立摘要清单，macOS 另校验 worker 和运行库的签名。
- 本机 Ubuntu 26.04 用 cargo-packager 0.11.8 构建了优化的 QA Debug deb 和 AppImage。AppImage 工具会给
  worker 和共享 provider 补 RUNPATH。打包前设置同一加载路径后，两种包内 OCR 资源与准备清单逐文件一致，
  解包 worker 均完成烟测。核对 deb 二进制和 AppImage 的 ELF Build ID 后，在 125% 隔离 X11 运行 deb 的
  解包程序和 AppImage 的启动入口。两种包均在冷托盘保持 worker 未启动。应用的 PATH 无 Python/Tesseract，
  OCR 无目录覆盖变量，打开图片后从包内加载 ORT，返回真实行框和三行段落。翻译夹具只接收被选中的文字，
  退出文字窗口后 worker 已回收。
- Linux `./scripts/ci-local.sh` 完整通过，11 项通过、0 失败、0 跳过。Windows GNU QA 入口交叉检查通过。
  Linux 本机 worker 要求 `GLIBC_2.43`，ORT 库的最高 glibc 符号版本为 2.27。Ubuntu 22.04 的实际运行
  需由目标系统构建和验证。Windows 准备 Microsoft app-local CRT 并在 MSI 解包后检查和启动 worker。
  macOS 的 ARM64 预构建 CPU 库最低目标为 14.0，工作流按固定 ORT 源码构建 Intel/ARM64 版本，检查 11.0
  部署目标和包内签名。Windows/macOS 原生打包及 Windows NSIS、两种 macOS 架构的干净安装仍待跑。
- 原始证据见 `target/test-artifacts/slint-stage5-distribution/` 中的 `verified-packages/SHA256SUMS.txt`、
  `host-qa-pack-verified.log`、`deb-ui-verified.log`、`appimage-ui-verified.log`、
  `ci-local-bundled-ocr.log` 和 `windows-gnu-qa.log`。

#### 阶段 5 · Windows OCR 许可打包修复

- Windows x64 QA 在准备 OCR 时用系统代码页解码 Cargo 元数据，其中包含无法解码的 UTF-8 字节。
  将 Cargo 的字节输出直接交给 JSON 解码器。用 ASCII locale 和实际 Windows 目标依赖图复现旧错误，
  修复后生成五份锁定的 Rust 依赖许可证。原生 MSI、NSIS 与安装后离线识字继续验收。
  [Windows QA 失败日志](https://github.com/51hhh/Clippy/actions/runs/45874590410/job/140098342533)
- 本地复验日志为 `target/test-artifacts/slint-stage4-macos-audio/windows-ocr-cargo-metadata-encoding.log`。

#### 阶段 5 · macOS OCR 源码拉取修复

- Apple Silicon QA 已编译完 OCR worker，随后在拉取 ONNX Runtime 时失败。复测微软源码仓库和固定提交均
  返回 404。微软同版本 NuGet、Maven 发行物只有 ARM64 的 macOS 动态库，Mach-O 最低版本为 14.0。
  [Apple Silicon QA 失败日志](https://github.com/51hhh/Clippy/actions/runs/45876990284/job/140106478702) ·
  [微软发行记录](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.24.2)
- ROCm 的公共 Git 镜像成功浅拉取同一发行提交 `058787ceead760166e3c50a0a4cba8a833a6f53f`。
  本地核对 Git 提交、树完整性、版本 1.24.2 和 ONNX 子模块 `d3f6b795aedb48eaecc881bf5e8f5dd6efbe25b3`。
  随包库继续从该源码构建，11.0 部署和架构校验由两种 macOS runner 复验。
- 源码证据见 `target/test-artifacts/slint-stage5-distribution/ort-macos-recovery/` 的
  `source-probe.log` 和 `source-submodule-final.log`。共享 CPU 库的依赖也已在 Linux 完成 CMake
  配置，见 `configure-linux.log`。DMG 签名、最低系统运行及干净安装离线识字继续验收。
- `55e4397` 的 Apple Silicon runner 成功从该源码打包，检查了最低部署版本、签名和包内 OCR worker 烟测，
  已上传 QA DMG。Intel 在同一份源码的 AVX2 编译报错。 [Apple Silicon QA](https://github.com/51hhh/Clippy/actions/runs/45882017894/job/140123407606)

#### 阶段 5 · macOS Intel OCR 编译修复

**Goal** 用固定的 ONNX Runtime 源码在 Intel runner 生成随包识字库。

**Requirements** 固定源码在 MLAS AVX2 写了 `if constexpr` 恒假分支的 Clang 局部诊断规则。CMake 探测
`-Warray-bounds` 后未把 `HAS_ARRAY_BOUNDS` 传给编译器。仅为 macOS Intel 配置该宏，沿用 11.0 部署目标和
固定源码提交。保留其他数组越界诊断。 [原生编译日志](https://github.com/51hhh/Clippy/actions/runs/45882017894/job/140123408075)

**Acceptance Criteria** 核对宏只启用上游的局部 pragma。原生 Intel 构建产出 DMG，检查架构、最低版本和签名，
用包内 worker、模型及运行库完成识字烟测。

**Out of Scope** 更新 ONNX Runtime 版本、替换源码、关闭全局警告和提高 macOS 最低版本。

- 本机 Clang 21 用固定源码和 MLAS 构建参数分别编译了宏启用前后的 AVX2 文件，目标文件逐字节一致。
  预处理结果确认宏启用了上游局部 pragma，同一编译单元在 pragma 之外的确切越界仍为错误。Linux Clang 21
  在旧参数下也能编译，原生 AppleClang 的编译结果仍需复验。
- 用打包脚本的两套 CMake 参数验证了 Intel 继承原 `CXXFLAGS` 并追加该宏、Apple Silicon 沿用原参数，两路
  均提交原来的 11.0 部署目标和源码 ID。编译证据在 `target/test-artifacts/slint-stage5-distribution/intel-clang/`。
- Intel 原生出包随后在编译 ONNX Runtime 图定义时失败。AppleClang 同时看到命令行定义 `1` 和生成头文件中的
  空宏定义。固定源码只用 `defined(HAS_ARRAY_BOUNDS)` 检查该宏。Intel 的补充定义需与上游模板的空定义一致，
  让图定义与 AVX2 编译单元共享同一条件，并保留其他数组越界诊断。
  [Intel 原生失败日志](https://github.com/51hhh/Clippy/actions/runs/45891508750/job/140155080411)
- 用固定源码的模板生成实际配置头，旧定义在 Clang 的严格编译中重现重复定义，空定义通过。固定的 MLAS AVX2
  源编译后目标文件逐字节一致，局部规则之外的实际越界表达式仍编译失败。打包驱动的两种调用继续使用锁定源码和
  11.0 部署目标。原始记录见 `target/test-artifacts/slint-stage5-ort-intel-macro.hgPiF9/`。

### 阶段 6 · 截图标注撤销与重做结果

- 截图窗口提供撤销和重做按钮，按同一选区的历史恢复最近一次标注。新标注截断重做记录，清空标注或改选区
  会清空两份历史。复制、保存和继续编辑从当前可见标注生成项目。
- 隔离 X11 验证工具栏、Ctrl+Z、Ctrl+Shift+Z 和 Ctrl+Y。新增箭头和清空操作都使旧记录无法恢复。重做后的
  矩形在剪贴板、PNG 和编辑器中的像素一致，进入编辑器仍可撤销。原生 Windows/macOS 键盘及混合 DPI 待验收。
- 本轮完整 Linux 门禁 11 项通过、0 失败、0 跳过。
  证据见 `target/test-artifacts/slint-stage6-capture-history/ci-local-final.log` 和 `capture-rectangle.png`。

#### 阶段 6 · 截图画笔、文字与马赛克接入结果

- 画笔按鼠标轨迹采样，笔迹、直线、箭头和椭圆预览使用实际选区坐标。输入文字时保留当前工具栏的鼠标操作，
  Enter 落字，Esc 取消文字，单击保存可提交当前输入。隔离 X11 的 100% 和 125% 缩放均验证直接输入、粘贴中文
  和一次点击保存。
- 马赛克在后台读取冻结缓冲，预览只给每个 12×12 源像素格保留一个颜色。输出沿用同一预乘平均规则。偏移
  视口、逆向框选、透明像素和不满整格的边缘都通过共享渲染测试。
- 3840×2160 虚拟 X11，FemtoVG QA 优化 Debug，约 3752×1960 像素的马赛克区域。五次从释放鼠标到画面
  出现格子的中位数为 93.1 ms，范围 86.0–163.3 ms。拖动期间采样点保留原色。松开前和格子出现后的应用 PSS
  增量为 0.09–0.66 MiB。这组数据记录可见预览，峰值与真实硬件的测量继续按发布阶段验收。
- Linux 完整门禁 11 项通过、0 失败、0 跳过。隔离 X11 逐项执行了三种标注的撤销和重做，复制、保存和
  打开编辑器后三份输出逐像素一致。Windows GNU QA 入口通过交叉检查，原生桌面输入法和混合 DPI 待验。
- 证据位于 `target/test-artifacts/slint-stage6-annotation-tools/` 的 `mosaic-4k-x11.log`、
  `caption-save-focus-final.log`、`caption-save-scale125.log`、`ci-local-final.log`、
  `capture-inline-tools.png` 和 `windows-gnu-qa.log`。

#### 阶段 6 · 冻结截图窗口速选接入结果

- 冻结画面先交给 Slint，随后在后台读窗口顺序和矩形。X11 使用 EWMH 堆叠和可见边框，GNOME Wayland
  使用已有 Clippy Shell 扩展。Windows 在一次枚举中读取 DWM 物理边界，macOS 在一次 Core Graphics
  查询中读取逻辑点边界。缺少窗口坐标能力的 Wayland 会话可以自由框选或单击空白选择整屏。
- 覆盖层悬停显示候选轮廓和窗口名，短距离点击用按下时的候选。窗框按各自冻结输出求交并保留整数源像素边界，
  马赛克预览和最终输出用同一选区。窗口列表按截图代次接收。自动测试覆盖负原点、两块不同比例的输出、
  前后层级、边框换算，以及不同源宽度下的精确裁切。
- 1280×800 的 Xvfb 与 Openbox 会话在 125% Slint 缩放下验证了重叠窗口、空白整屏后重新拖选、取消重开，
  对复制和保存输出逐像素比较。隔离 GNOME 50.1 加载仓库的实际扩展并读取其窗口位置，两次鼠标命中分别得到
  403×257 和 261×179 的 PNG，均与合成窗口的预期像素一致。QA 二进制 SHA-256 为
  `b89ff114ad693f57d22686325c8d28905aebe0c727ec5020419292e4fc313d0c`。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU QA 入口交叉检查和 macOS Intel、Apple Silicon
  平台层交叉 Clippy 通过，三种目标的 vendored xcap 严格交叉 lint 也通过。Windows/macOS 实机、混合 DPI、
  跨屏合成和 Shell 扩展安装入口按后续验收继续。
- 原始证据见 `target/test-artifacts/slint-stage6-window-pick/` 下的 `capture-window-hover.png`、
  `openbox-scale125.log`、`gnome-shell-window-pick.log`、`gnome-picked-0.png`、`gnome-picked-1.png`、
  `ci-local-final.log`、`windows-gnu-qa.log`、`macos-platform.log`、
  `windows-xcap-vendor-lint.log` 和 `macos-xcap-vendor-lint.log`。
- GitHub Ubuntu 门禁曾在关闭上层窗口、重新框选时读到尚未重绘的参考图。隔离 Xvfb 探针连续 30 次在
  上层窗口取消映射时测到交叠区域的 10,625 个旧像素，等待下层窗口重绘后全图恢复。夹具现在先用下层
  原图确认整块屏幕像素已恢复，再触发新截图。125% 下重跑十次均通过四个速选场景，保留逐像素比对。
  本地证据见 `target/test-artifacts/slint-stage4-macos-audio/x11-exposure-probe.log` 和 `window-pick-repaint-10.log`。
  [Ubuntu 失败记录](https://github.com/51hhh/Clippy/actions/runs/45865306493/job/140066511471)

#### 阶段 6 · 跨屏框选与图像合成接入结果

- 每个覆盖层继续持有自己的冻结帧。按住鼠标跨屏时，只把同一个桌面选区裁到各屏显示。松手后，复制、保存和
  进入编辑器都使用同一份已校验的合成参数。后台按最高参与密度对齐像素，空隙保留透明，同密度行直接拷贝。
  超过现有图像预算时，工具栏提示缩小选区。单屏继续使用原有框选、窗口速选、标注及持续采集入口。
- 单测覆盖负原点、逆向拖拽、布局空隙、1× 与 2× 采样、纵向帧、分数密度接缝和像素预算。Xvfb 的两个
  RandR 输出在 125% Slint 缩放下实际显示了同一个框选，第二屏工具栏保存的 780×480 PNG、反向拖拽
  复制和编辑器重新复制都与源像素一致。还验证了接着做单屏框选及两种取消方式。
- GNOME 50.1 的隔离双屏分别运行在 1× 和 2×。持鼠标跨屏时两屏实时揭示选区，目标屏保存的 900×460 PNG
  与两块独立冻结帧按 2× 投影的结果逐像素一致。Sway 隔离双屏使用直接采集，保存的 730×520 PNG 同样
  逐像素一致。两种 Wayland 会话都验证了屏幕间空隙的透明像素。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口交叉检查、macOS Intel
  与 Apple Silicon 平台层交叉 Clippy 通过。
  Windows/macOS 原生桌面、多输出 Portal 授权及实体显示器热插拔继续验收。
- QA 二进制 SHA-256 为 `229d11aa760f9d81dd4124857e19ac8920ce3897060493795b89ce38d55ab888`。
  证据位于 `target/test-artifacts/slint-stage6-desktop-capture/` 的 `x11-dual-output.log`、
  `slint-desktop-drag-x11.png`、`gnome-mixed-output.log`、`gnome-cross-composed.png`、
  `sway-direct-output.log`、`sway-cross-composed.png`、`ci-local-final.log`、
  `windows-gnu-qa.log` 和 `macos-platform.log`。

#### 阶段 6 · GNOME 窗口速选扩展管理结果

- 截图设置按需读取状态并安装内嵌 v5 扩展。首装写入当前用户的扩展目录并提示重新登录。已经加载的扩展通过
  Shell 启停，只有携带有效私有令牌的窗口列表调用成功后才显示可用。更高版本和其他路径安装的扩展由原渠道管理。
- 隔离 GNOME 50.1 从空目录经实际设置按钮安装，保留另一个已启用扩展，生成权限为 `0600` 的令牌。
  在独立 D-Bus、PipeWire 和 Shell 会话重新登录后，设置显示 v5 可用。真实指针悬停并点击重叠的合成窗口，
  保存的 403×257 PNG 与上层窗口逐像素一致。独立回归还验证了下层窗口露出部分的 261×179 PNG。
- 全局用户扩展开关关闭时设置显示对应状态。停用再启用沿用原令牌，修复替换权限过宽的令牌，移除清理自身的
  文件和设置条目。四个测试分别覆盖内嵌协议与私有权限、保留旧令牌和未知文件、保护较新版本和符号链接、
  以及其他扩展条目中的引号和逗号。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口交叉检查和 macOS 双架构平台层
  交叉 Clippy 通过。正式安装包和其他 GNOME 版本继续验收。系统瞬态菜单和实体全局截图快捷键仍按 v5 计划验证。
- QA 二进制 SHA-256 为 `9e6f491f8a91dd91c6a5b4ebacd170e384f1c5bb1c310ae0b2dd7c9302d7038e`。
  证据位于 `target/test-artifacts/slint-stage6-gnome-helper/`，包括 `gnome-fresh-login.log`、
  `gnome-window-regression.log`、`helper-awaiting-login.png`、`helper-ready.png`、`helper-window-pick.png`、
  `ci-local-final.log`、`windows-gnu-qa.log` 和 `macos-platform.log`。

#### 阶段 6 · 原生快捷键保存与回滚结果

- X11、Windows 和 macOS 保持同一个原生管理器。先尝试注册新增按键，再释放不再使用的按键，原子提交配置后
  切换动作分派。中途失败反向恢复本次注册变化。交换动作时保留仍在使用的物理按键。
- 同一目录写入临时配置并提前收紧权限，以原子替换作为提交点。避免替换后再做可能失败的权限操作，导致磁盘与
  运行状态分别落在两版配置。Windows 保留同卷 `MoveFileExW` 路径。
  [MoveFileExW 合同](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)
- 隔离 X11 从真实设置按钮保存。验证录制及手填、重复键校验、新剪贴板和截图键可用、旧键静默，以及剪贴板和
  贴图键互换后均触发新动作。另一个 X11 客户端占用第二个拟注册的组合时，第一组新注册也被撤销，旧配置字节及
  旧键保持。人为阻止临时文件写入后同样保留旧状态，移除故障后成功重试。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 平台层严格 Clippy 和默认录屏特性的 Slint QA
  入口交叉检查通过，macOS Intel 和 Apple Silicon 平台层严格交叉 Clippy 通过。Windows/macOS 原生桌面继续验收。
- 隔离 GNOME 50.1 原生服务探针确认，修改 `binding` 后同一个 `gsd-media-keys` 进程能分派新键并停止旧键，
  只交换 `command` 可复用已注册的物理键。Slint 的 GNOME 批量保存和其他 Wayland 的系统配置入口仍待接入。
  [GNOME 媒体键变更处理](https://github.com/GNOME/gnome-settings-daemon/blob/50.0/plugins/media-keys/gsd-media-keys-manager.c#L773-L805)
- QA 二进制 SHA-256 为 `12fb7a40c2de2c200d5ff25053127de31671504968d52eed36bae382a61ea263`。
  证据位于 `target/test-artifacts/slint-stage6-live-shortcuts/`，包括 `ci-local-final.log`、
  `native-shortcut-conflict.png`、`native-shortcut-write-error.png`、`windows-gnu-qa.log`、
  `macos-platform.log` 和 `gnome-key-update-probe.log`。

#### 阶段 6 · GNOME Wayland 快捷键保存与回滚结果

- 保存由已有的 GNOME 快捷键线程处理。核对自定义条目和系统键位后，更新属于当前应用身份的 GSettings
  条目。互换时保留原物理键，在媒体键服务中换动作命令。配置原子提交失败则反向恢复本次更改的值。
- 隔离 GNOME 50.1 使用真实设置按钮和媒体键服务验证新键、旧键关闭、自定义条目占键与系统换窗键冲突。
  两个冲突均保留原配置字节及其他应用的快捷键。阻止临时文件写入后验证回滚和原键触发，移除故障后重试成功，
  互换后分别用按键打开剪贴板和贴图。独立用例在相同构建上保存截图键，新键启动 v5 覆盖层，旧键停用。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口交叉检查通过，macOS 双架构
  平台层严格交叉 Clippy 通过。安装包与其他 GNOME 版本继续验收。Shell 直接注册的键仍受公开 API 的可观察范围限制。
- QA 二进制 SHA-256 为 `944be4661f113d9617a22ec87742074a0ef218f3c079a0cbd3efc21d94a5dd7e`。
  证据位于 `target/test-artifacts/slint-stage6-gnome-hotkeys/`，包括 `gnome-settings-final.log` 的前三组通过记录、
  `gnome-screenshot-hotkey.log`、`ci-local.log`、`windows-gnu-qa.log` 和 `macos-platform.log`。
  综合夹具的截图页后续改为独立会话验证，避免前置滚动位置和虚拟输入状态影响该用例。

#### 阶段 6 · Wayland Portal 快捷键设置结果

- 非 GNOME Wayland 的通用与截图设置都显示 Portal 回报的键位。Portal 2 使用原会话发送 `ConfigureShortcuts`，
  即使首次授权取消也保留修改入口。Portal 1 保留系统设置指引。会话不支持或关闭时显示不可用状态。
- 订阅本会话的 `ShortcutsChanged` 并更新显示与动作分派。保存历史限制、主题或截图选项保留本地首选键位，
  这些值仍用作下次绑定的首选触发键。
  [Portal 合同](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html)
- 在隔离 Sway 的实际窗口与独立 D-Bus 上，用模拟服务分别验证缺少接口、Portal 1 与 Portal 2。状态匹配，
  两页显示与服务一致，其他会话的信号不改变本会话。有效激活信号打开剪贴板，退出回收会话。服务关闭会话后，
  打开的设置立即切到不可用。模拟 Portal 2 的初次取消、配置请求与后续重新分配均已覆盖。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的 Slint QA 入口交叉检查通过，macOS 双架构
  平台层严格交叉 Clippy 通过。隔离 KDE 的实验后端未导出快捷键接口，另一组嵌套 KWin 在启动时退出，
  系统配置窗口和真实桌面的实体键盘继续在 KDE 安装包上验收。同一构建的隔离 GNOME 复验了 v5 截图热键。
- QA 二进制 SHA-256 为 `773319a4efe561cec9362516860f682403f6b2ceef1d6cb6494c19269e90053b`。
  证据位于 `target/test-artifacts/slint-stage6-portal-shortcuts/`，包括 `portal-v0-final.log`、
  `portal-v1-closed-verified.log`、`portal-v2-full.log`、`kde-provider-probe.log`、`kde-accelerator-probe.log`、
  `gnome-v5-regression.log`、`ci-local.log`、`windows-gnu-qa.log` 和 `macos-platform.log`。

#### 阶段 6 · 设置原生文件选择结果

- Linux 使用 FileChooser Portal，Windows/macOS 用原生面板。截图目录和 OCR 清单回填本次设置草稿，备份
  路径留空时从导入或导出按钮打开系统选择器。继续接受手填路径与原有 `.clippy.zip` 格式。
- 隔离 X11 使用实际 GTK Portal 对话框验证窗口归属、取消、重复点击、含空格的目录和清单路径。选路径后配置
  保持原字节，点保存后写入配置并向新目录产出 PNG。用系统面板导出、导入 ZIP，重新选择同名归档时保留原件。
- 独立 D-Bus 用延迟响应核对关窗后旧选择不会触发归档，非本地 URI 被拒绝。没有 FileChooser 的独立会话显示
  错误反馈，手填路径仍成功导出。ELF 依赖检查确认 QA 程序未链接 GTK、WebKit 或 JavaScriptCore。
- 完整 Linux 门禁 11 项通过、0 失败、0 跳过。Windows GNU 的默认 Slint QA 入口交叉检查与 macOS 双架构
  平台层严格 Clippy 通过。归档线程变更后，隔离 GNOME Wayland 实际打开 GTK 选择器并取消。D-Bus 记录确认
  `OpenFile` 带 Wayland 父窗口句柄，取消保留配置。证据位于 `gnome-picker.log` 和 `gnome-picker-dbus.log`。
  其他 Wayland 桌面、Windows 和 macOS 原生桌面及安装包继续验收。
- QA 二进制 SHA-256 为 `ff6579e561dd4e0180f5c3c3b87df63a32b1f1f2ba4e5495a2ed8e53446376d9`。
  证据位于 `target/test-artifacts/slint-stage6-file-dialogs/`，包括 `real-x11.log`、`late-x11.log`、
  `unavailable-x11.log`、`linux-dependencies.log`、`ci-local.log`、`windows-gnu-qa.log` 和 `macos-platform.log`。

#### 阶段 6 · 归档后台写入结果

- SQLite 工作线程把一次归档快照经容量为一的通道交给按需启动的写入线程。ZIP 清单、内容摘要、私有临时文件、
  同步及禁止覆盖沿用原协议。归档作业收尾或正常退出时回收写入线程。
- 用隔离 X11 下同一份合成数据导出 25,178,986 字节的 ZIP。在同目录临时文件的 `fsync` 暂停写入。
  修复前的同步发生在 `clippy-storage`，1.8 秒观察内新复制的文本未入库，放行后才可查。修复后同步发生在
  `clippy-archive-export`，新剪贴板文本在单次样本约 155 毫秒内入库，恢复写入前已能在历史列表看到。
  两份 ZIP 的 CRC 校验均通过，新文本未进入已经交付的快照。
- 另以短归档验证正常退出等待落盘、注入同步错误后清理临时文件以及重试成功。真实 Portal 导入导出、
  重名保留原件和截图目录选择在最新二进制通过复测。完整 Linux 门禁 11 项通过、0 失败、0 跳过，
  Windows GNU 的 Slint QA 入口交叉检查通过。
- 对照来自 `7bff5f5` 的 QA 构建。新 QA 二进制 SHA-256 为
  `fe1386acd6838931f1adea63b0597d5359ef91e5afdefb77cd06e6356c41990d`。证据位于
  `target/test-artifacts/slint-stage6-archive-worker/`，包括 `before.log`、`after.log`、`quit.log`、`retry.log`、
  `real-file-dialogs.log`、`ci-local.log` 和 `windows-gnu-qa.log`。原生安装包的并发和磁盘故障验收仍待复测。

#### 阶段 6 · 设置 OCR 诊断结果

- 检查使用已保存配置和识别入口的同一引擎选择。截图页按需启动一个后台任务，等待期间只保留最新请求。
  包准备脚本、诊断和 worker 使用同一份固定模型清单，Rust 端共用有界摘要校验。
- 隔离 X11 用实际包内资源验证健康、缺运行库、字典摘要损坏与恢复。编辑草稿不会提前切换引擎。保存无效的
  增强清单时显示 Tesseract 和缺失原因，真实校验通过的清单显示增强 OCR。延迟版本探测时关窗重开并保存停用，
  旧检查不会覆盖新状态。重新启用并清空清单后回到内置引擎。
- 对该过程跟踪进程启动并读取应用进程映射，诊断只见 Tesseract 的 `--version`，未执行 OCR worker 或配置中的
  Python，应用未加载 ONNX Runtime。用重建 worker 和真实模型在 125% 隔离 X11 复验了复制行框、按需发送段落、
  显示译文和关窗回收。样本的增强清单只用于静态校验，增强推理仍沿用原测试范围。
- 独立 worker 的 Release 单测、严格 Clippy 和资源准备脚本的打包校验通过。完整 Linux 门禁 11 通过、0 失败、
  0 跳过。Windows GNU QA 入口交叉检查和 macOS 双架构视觉层严格 Clippy 通过。
  Windows/macOS 原生桌面与正式安装包继续验收。
- QA 二进制 SHA-256 为 `4e410cec28e686a08e289a4b66b2a7546a73d03abab168f2bc657632b630c341`。
  证据位于 `target/test-artifacts/slint-stage6-ocr-status/`，包括 `x11-ocr-status.log`、`ocr-exec.trace`、
  `package-ocr-x11.log`、`prepare-bundle.log`、`worker-tests.log`、`worker-clippy.log`、`ci-local.log`、
  `windows-gnu-qa.log` 和 `macos-vision.log`。

#### 阶段 6 · 界面语言接入结果

- 沿用 `AppConfig.language`。Slint 界面和 Rust 生成的标签共用随二进制编译的词表。保存成功后在同一进程内
  更新托盘、窗口和动作搜索。主题、实体快捷键、路径、剪贴板原文与翻译服务参数沿用原数据。
- 同一个 QA 二进制在 100% 和 125% 隔离 X11 各通过 9 个场景。覆盖跟随中文系统、模拟写入失败并重试、
  中文系统重启后仍用显式英文、切回中文且在英文系统重启后保留、重新跟随当前系统。托盘、设置、OCR 诊断、
  剪贴板搜索和原文、动作搜索与键盘打开、贴图、录屏音源和截图标注均实际操作。已查看 125% 的中英文设置
  与中文搜索截图。GNOME 50.1 隔离 Wayland 确认窗口速选状态和说明可显示中文并保留实际扩展版本。
- 新版完整 Linux 门禁 11 通过、0 失败、0 跳过。Windows GNU Slint QA 入口交叉检查通过，macOS Intel
  和 Apple Silicon 的系统语言检测库交叉检查通过。macOS 整应用交叉检查需要 Apple 工具链，Windows/macOS
  原生桌面语言、字体和安装包继续验收。
- QA 二进制 SHA-256 为 `7ac16fcdf733d62247dd6c315f0e24206cbffae904dc083861e8f340bec88171`。
  证据位于 `target/test-artifacts/slint-stage6-language/`，包括 `ci-local-final.log`、`x11-language-final.log`、
  `x11-language-scale125.log`、`gnome-language.log`、`windows-gnu-qa-final.log`、`macos-locale-arm64.log`、
  `macos-locale-intel.log` 与两种缩放的窗口截图。

#### 阶段 6 · 清理剪贴板历史结果

- 设置关于页的数据与备份新增清理按钮，确认前显示删除范围。取消或切走当前页会收起确认。存储线程使用
  现有清理事务，返回后刷新历史和统计。关于页的 Slint 徽标按组件的最小布局高度显示。
- 隔离 X11 用实际设置窗口验证了确认、取消和切页。清理后只保留收藏，贴图、收藏的译文、全文索引和系统
  剪贴板通过对照。关闭设置后第二实例仍可唤醒主窗口。Linux 完整门禁 11 通过、0 失败、0 跳过。
- 证据位于 `target/test-artifacts/slint-stage4-macos-audio/` 的 `ci-local-clear-history-final.log`、
  `clear-history-confirm-en.png` 和 `clear-history-confirm-zh-CN.png`。Windows/macOS 原生设置页待验收。

#### 阶段 6 · 图片扫码结果与复制

- 图片查看器、贴图和动作面板共用扫码结果窗。结果列表保留码制与原文，原图只绘制共享解码器提供的定位点。
  选择条目或定位点会同步高亮。可复制单条原文或全部结果，结果达到上限时显示提示。
- 隔离 X11 的 100% 和 125% 缩放使用 QR Code 和 Code 39 混排图，核对了各自定位、逐条复制、全部复制和
  空白图。另用离线 OCR 与回环服务复测 125% 下选行、选段和译文回填。证据见
  `target/test-artifacts/slint-stage6-code-results.1m2rAmfB/`。
- 新用例已加入 X11 桌面回归。本地完整门禁 11 项通过、0 失败、0 跳过，见同目录的 `ci-local-final.log`。
- 截图工具栏直接扫描单屏和跨屏选区。扫描使用冻结帧和已确认的标注，共用图片查看器的结果列表。识别完成后，
  原屏定位点和结果列表联动，复制、保存和继续标注仍可使用。改选区、改标注或关闭时立即清理结果。
- 隔离 X11 通过 100% 和 125% 的 QR Code 与 Code 39 混合图、逐项和全部复制、无结果后继续复制原图，
  以及遮挡 QR Code 后只读出未遮挡的一维码。跨屏测试同时校验两屏定位和合成图像素。4K 选区改动和关闭后，
  后台任务均返回两个候选码，界面丢弃这两次过期结果。
- 隔离 Sway 等两块输出的条码底图呈现后取基准。实际指针拖选后显示跨两屏的定位点，点击左屏定位点会在
  右屏结果区选择对应条目。保存的 780×500 PNG 与冻结底图合成逐像素一致，包含透明显示器间隙。
- X11 编辑器原用固定时间等待后台渲染。在隔离会话延迟编辑器处理输入后，复现新矩形可见但复制仍无新标注
  的 Ubuntu 断言。用例改为等待界面呈现新矩形、确认撤销已更新预览，并在下一步前等待按钮恢复。
  复测保留了复制和 PNG 像素相等及贴图修订检查。
- 新增证据位于 `target/test-artifacts/slint-stage6-overlay-scan.6luAyu8b/`，包括
  `sway-scan-r3.log`、`desktop-125-r2/run.log`、`stale-4k/run.log`、
  `editor-delay-baseline/run.log`、`editor-delay-fixed/run.log` 和 `ocr-paragraph-125/run.log`。
  同目录 `full-ci-final/run.log` 记录当前源码的 Linux 完整门禁为 11 通过、0 失败、0 跳过。
  Windows、macOS 和实体 Wayland 的安装包待验收。

#### 阶段 6 · 查看器可编辑保存与重开结果

- 查看器沿用同一合成像素，先准备原子 PNG 写入，再登记 SQLite 修订，文件发布后复制图像。贴图和查看器使用
  同一套根图编码、修订登记和读取。普通导出继续流式编码到临时文件。
- 隔离 X11 实际拖入 PNG，绘制矩形后保存两次。文件和剪贴板像素一致，两个文件均为扁平 PNG，重名保留
  原文件和同一修订。重启后再次拖入，复制结果的 RGBA 摘要匹配，撤销恢复根图。历史贴图复用原修订。
  实测回归发现标注坐标读取时末位变动会新建修订，启用 SQLite 文档数值的精确解析后通过。
- 同一 X11 用例还通过一个像素改动后的普通图像打开，及三个独立数据库的旧 iTXt 导入。renderer v2 的旧格式
  v2 和 v3 保留原图与标注。renderer v1 从旧合成图开始新修订。另存文件均不写回工程块。
- 隔离 X11 与无 XWayland 的隔离 GNOME Wayland 均使用真实 GTK Portal 取消并选择本地 PNG。X11 保存
  与复制的像素相同。GNOME 保存像素一致，剪贴板后端尝试连接 X11 后失败，界面显示文件已保存及复制失败。
  纯 Wayland 剪贴板和实体 Wayland 的安装包验收继续保留。
- 证据位于 `target/test-artifacts/slint-stage6-viewer-revisions.Wda94EXv/`，包括 `viewer-x11-r8/run.log` 的根图、
  合成 PNG 和重开 RGBA 摘要，以及 `gtk-picker-final.log`、`gnome-picker-final.log`。完整 Linux 门禁
  11 通过、0 失败、0 跳过，见 `full-ci/run.log`。门禁验证了目录写入失败不登记修订，存储不可用不留下半成品。
  Windows 和 macOS 安装包的文件拖入、选择器及重开待验收。

#### 阶段 6 · 原生表格预览结果

- 历史和工具共用顺序文档模型。HTML 的说明文字、表头和合并列按源顺序展示，Markdown 按声明的列对齐。
  Slint 在界面线程创建视图模型，解析继续在原有后台任务运行。宽表可横向滚动，并支持在单元格内选中文字。
- 五个解析用例覆盖普通富文本、Markdown 表格顺序与列对齐、HTML Unicode 与列合并、大小限制及未支持的表格结构。
  隔离 X11 浅色和深色均从两个入口滚到最后一列并复制准确文本。旧的纯文本、HTML 选择和敏感项回归也通过。
  记录位于 `target/test-artifacts/slint-native-tables/` 的 `model-tests.log`、`light-final/` 和 `dark-final/`。
- 同一源码的完整 Linux 门禁 11 项通过、0 失败、0 跳过，见同目录的 `ci-local.log`。随包跨平台测试、跨行合并
  和嵌套表格继续验收。

#### 阶段 6 · 原生代码预览结果

- Syntect 5.3.0 采用纯 Rust 正则后端。two-face 0.5.2 的扩展语法包含 TypeScript、Swift 和 Kotlin。
  工作任务仅在需要高亮时解压语法，结束后释放语法和正则对象。输出两个主题的 Slint 可选文本。
  QA 与正式包清单均包含嵌入语法的许可。无语言信息的纯文本继续使用原侧栏。
- 七项文档解析测试通过，覆盖 Rust、TypeScript、shebang、表格、文字顺序、未知语法及超长行。
  浅色和深色 X11 均验证历史 Rust 语法颜色与原样复制、Markdown TypeScript 选择复制和 JSON 格式化。
  含 Unicode、制表符、空行和结尾换行的样本在剪贴板中逐字节一致。截图和运行日志见
  `target/test-artifacts/slint-native-code/` 的 `gate-light/` 和 `verified/dark/`。
  完整本地门禁 11 项通过、0 失败、0 跳过，见 `ci-local.log`。
- 独立进程对 50 字节 Rust 样本执行三次冷解析，语法装载、高亮和生成双主题文本合计 35.2–47.0 毫秒。
  销毁语法和文档后 PSS 仍约 11 MiB。探针请求 glibc 回收空闲堆页后回落约 4.8 MiB。
  见同目录的 `highlighter-allocator.log`。应用关窗实测及正式 50 MiB 验收使用各自的进程树样本。
- 复用同一门禁 QA 二进制补测 FemtoVG 软件 OpenGL 下的进程树 PSS。一次隔离 X11 样本从冷托盘
  27.30 MiB 到普通预览 137.96 MiB、代码预览 153.97 MiB，关闭后 12/60 秒为 149.64/149.51 MiB。
  有效代码通过实际选择复制确认。日志为 `memory-x11-resumed.log`，二进制以
  `verified-qa-sha256.txt` 校验。正式桌面和正式渲染器的性能验收仍待完成。
- 表格提交 `d188848` 的 Ubuntu 22.04 CI 在复制 Markdown 最后一列时出现断言失败。
  夹具改为在滚动后按屏幕上实际的正文像素定位单元格，保留对实际剪贴板值的检查。新夹具通过
  深浅两套 X11 回归。Windows、macOS 和本次 Jammy CI 按新提交核对。
  [上一版 Ubuntu CI](https://github.com/51hhh/Clippy/actions/runs/46023370867/job/140588409931)

#### 阶段 6 · 连续输入时的历史搜索结果

- 隔离 X11 中用 SQLite 写锁暂缓工作区分组写入，再输入 `nqacodepreview`。原 `264a399` 在分组写入成功后
  仍无法显示搜索结果，面板报存储请求队列已满。日志和失败画面见
  `target/test-artifacts/slint-history-refresh/before/`。
- 每次刷新记录当前输入，最多提交一个历史查询。查询返回时跳过过期结果，立即取最新输入。共享队列暂满时
  由窗口定时器重试，成功、关闭窗口或遇到永久错误时停止。数据库写入继续走原队列。
- 同一场景修复后显示唯一命中并打开 Rust 高亮预览，分组创建、移动和恢复均通过。Linux 完整门禁
  11 项通过、0 失败、0 跳过。日志见 `target/test-artifacts/slint-history-refresh/ci-local-final.log`。
  同一提交的原生 CI 和安装包验证另行记录。

### 阶段 7 · macOS Intel 冷构建时限结果

- Intel QA 作业约 85 分钟后被取消。前 49 分钟完成环境准备、宿主测试和应用构建。后续编译随包 ONNX Runtime，
  结束时 CMake 报告 81%，仍在编译 CPU provider。同一轮 Linux x64、Windows x64 和 macOS Apple Silicon
  已生成 QA 包。 [Intel 作业](https://github.com/51hhh/Clippy/actions/runs/45903965404/job/140196168460)
- QA 和正式 Slint 工作流只将 Intel 的总时限设为 120 分钟。两套 YAML 的实际矩阵及版本测试已核对。
  Linux 完整门禁 11 通过、0 失败、0 跳过。新的 Intel 冷构建仍需通过原生出包和 OCR 烟测。

#### 阶段 7 · macOS Intel QA 独立准备结果

- 120 分钟的这一轮，进入离线 OCR 步骤后约 42 分钟被取消。最后一条编译进度为 82%，仍在编译 CPU provider。
  [原始 Intel 作业](https://github.com/51hhh/Clippy/actions/runs/46014875336/job/140559348896)
- Intel QA 的 OCR 准备与 DMG 出包分别运行。准备作业成功后上传同一次工作流的归档。Intel 出包验证源码 SHA、
  归档 SHA-256 和现有 OCR 清单，打包后继续验签和运行 worker。Apple Silicon、Linux 与 Windows 可独立出包。
- 本机使用已有 Linux OCR 资源执行 YAML 里的归档和接收命令。交换后 worker 可直接运行并通过烟测，来源 SHA
  错误、归档改动和清单内文件改动分别被拦截。证据在 `target/test-artifacts/slint-intel-ocr-workflow/transport.log`。
- 两份工作流通过 actionlint。发行脚本的三项测试和 Linux 完整门禁通过，门禁为 11 通过、0 失败、0 跳过，
  日志在同目录的 `ci-local.log`。Intel 与 Apple Silicon 的原生 QA 和正式路径继续验收。
- `7aa300c` 首次运行的 Intel 准备作业在初始化时无法解析 `actions/checkout` 的固定提交。该提交在上游存在，
  同轮 Linux、Windows 和 Apple Silicon 均已完成出包。其余作业完成后，Intel 单独重试仍在同一步失败，
  两次均未进入 OCR 编译。
  [Intel 作业](https://github.com/51hhh/Clippy/actions/runs/46343142105/job/141599227191) ·
  [Intel 重试](https://github.com/51hhh/Clippy/actions/runs/46343142105/job/141615300901) ·
  [固定 checkout 提交](https://github.com/actions/checkout/commit/3d3c42e5aac5ba805825da76410c181273ba90b1)
- 两次失败日志里的 checkout 提交号只有 37 个字符。与同轮成功的 macOS 出包固定提交比较，Intel 准备作业漏了
  3 个字符。修复采用同一完整提交，原生 runner 继续验证冷构建。
- `slint-release.test.mjs` 的新用例在旧提交号上复现失败，修正后与预发布用例一并测试，六项通过。`actionlint` 核对了
  原生 QA、共用 macOS QA、发布和常规构建工作流。
- `19c660c` 的原生 QA 已完成 Intel OCR 归档和 Intel DMG 出包。出包作业校验同次归档、签名并执行 OCR 烟测。
  同一 SHA 的 Linux x64、Windows x64、macOS Intel 与 Apple Silicon 安装包都已上传，正式签名和实际安装仍按发布验收执行。
  [四架构 QA](https://github.com/51hhh/Clippy/actions/runs/46353272874) ·
  [Intel DMG](https://github.com/51hhh/Clippy/actions/runs/46353272874/job/141645526392)

#### 阶段 7 · 旧客户端更新草稿结果

- 下载 GitHub 正式 `v0.1.21` 的 AppImage、签名和 `latest.json`。与发布配置核对信任公钥和 URL，确认签名字段
  对应公开的 `.sig`。`minisign` 和旧版锁定的 `minisign-verify 0.3.0` 均校验通过，该 Rust 库也验证了现有
  `cargo-packager signer` 签署的 Slint AppImage，并拦截修改版。
  [正式旧版](https://github.com/51hhh/Clippy/releases/tag/v0.1.21) · [Tauri v2 更新格式](https://v2.tauri.app/plugin/updater/#building)
- 按 `v0.1.21` 的 npm 锁文件校验了 Tauri CLI 2.12.3 的归档。它生成的带密码测试密钥可由 `cargo-packager`
  读取，签名结果由旧版同版本验签库通过。测试使用一次性密钥，验证完成后销毁私钥。
- 用实际工作流的采集、签名和清单生成命令测试四平台。Linux 使用真实候选 AppImage，其余使用合成包验证流程。
  四个平台的签名和下载 URL 均匹配。错误源码 SHA、修改的安装包、同步改动的摘要以及错误公钥均未生成清单。
  日志在 `target/test-artifacts/slint-stage7-updater/` 的 `draft-fixture.log` 和 `legacy-parser.log`。
- 旧客户端请求 GitHub 的 `releases/latest`。草稿原先缺少预发布标记。现在路由器从 SemVer 输出标记，
  `gh release create` 和 `edit` 都使用该值。取 YAML 实际命令，在本地对稳定 tag 和 RC tag 各跑新建、
  重跑和已有正式发版三种状态，核对预发布标记、上传和已发布时拒绝写入。见同目录 `draft-channel.log`。
  [GitHub 稳定版本选择](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)
- 预发布回归用例在修复前失败。沿用旧前端锁定的 Vitest 4.1.11 独立执行路由测试，18 项通过，见同目录
  `legacy-route-vitest.log`。
- Linux 本地完整门禁复跑 11 项通过、0 失败、0 跳过。首轮在链接 QA 程序时中止，GNU 链接器复查报告
  临时输出空间不足。把临时输出移到工作区 ext4 后，QA 程序成功链接，完整门禁也通过了隔离 X11 桌面回归。
  日志见同目录的 `ci-local-tmpfs-link-failed.log`、`qa-link-bfd-ext4.log` 和 `ci-local.log`。
- 在隔离 X11 按同一个 AppImage 启动路径演练替换。验签后，先用正式 `v0.1.21` 入库合成历史，再原位替换为
  由测试密钥签署的早期 `475c62c` 候选。Slint 启动后可读旧历史，并保留原配置和 SQLite 备份。模拟写入中断后
  用备份恢复，旧 AppImage 从原路径重新启动，SQLite 完整性检查通过。测试进程关闭了 AppImageLauncher 整合提示。
  证据为 `appimage-rollback-isolated.log`。正式密钥、原生 macOS 归档和旧客户端自动取包更新继续验收。

#### 阶段 7 · Linux deb 启动项验证

- 从正式 v0.1.21 deb 和早期 `475c62c` 正式 Slint deb 解包，使用隔离的 GIO 桌面数据目录查询。
  旧包的 `com.clippy.app.desktop` 可见，`Clippy.desktop` 可解析且不出现在应用列表。新包基线的两个 ID
  均无法解析，唯一可见入口 `clippy-app.desktop` 没有原来的窗口类。
- 用同一个 `475c62c` 应用二进制和更新后的正式打包配置重新生成 deb。对比包内主程序逐字节一致。
  三个入口均解析到 `clippy-app`，窗口类为 `com.clippy.app`。仅旧版原有主入口在应用列表可见。Release 的
  Linux 打包门禁也对三个入口做内容检查。证据位于 `target/test-artifacts/slint-stage7-apt-upgrade.nKX884XM/`。
- 完整 Linux 本地门禁 11 项通过、0 失败、0 跳过，见 `ci-local-desktop-id.log`。GNOME 实机的收藏点击待复测。

#### 阶段 7 · Linux deb 实际覆盖安装与回滚

- 独立 Ubuntu 26.04.1 容器由 APT 安装 GitHub 正式 `v0.1.21` 的 Ubuntu 22 deb，普通用户启动托盘并从外部剪贴板
  产生历史。使用上述带三个启动项的候选 deb 原位升级到 `v0.2.0`。同一个 `clippy` 软件包、可执行入口和
  `com.clippy.app` 数据目录可继续使用。检查 SQLite、首次启动生成的备份，以及测试设置和两个快捷键值。
- APT 显式降级回原包。将合成配置和数据库写成中断状态，再用 Slint 生成的备份恢复。旧版重新注册托盘，能读到
  原历史并捕获新一条历史，SQLite 完整性检查通过。证据为同目录的 `isolated-apt-desktop-candidate.log`。
- 候选使用 `475c62c` 应用二进制与 `fc75956` 的 deb 启动项配置。该应用需要 glibc 2.43。最终 Jammy 产物、签名
  客户端升级、贴图和密钥引用仍待验收。
- Ubuntu 26.04.1 又使用 `ab0e234` 的实际 Skia deb 测试。APT 升级、首次启动生成备份、历史和设置快捷键、
  模拟损坏后的备份恢复及 APT 降级均通过。见 `target/test-artifacts/slint-linux-skia-release/production-apt-upgrade.log`。

#### 阶段 7 · Slint 检查更新与验签结果

- 设置的关于页手动请求原有稳定清单。隔离 X11 的发布候选读取公开清单后正确显示当前版本，关闭再打开设置
  可看到结果。QA 包的关于页与生产更新操作隔离。
- 更新模块复用 v0.1.21 的发布公钥。模拟 v0.1.20 请求真实稳定 AppImage，按块写入并验证了
  99,539,448 字节。模拟 v0.2.0 请求同一清单正确定为无需更新。验证完成后回收临时安装包。
- 发行签名脚本用一次性密钥验证了六个资产。Linux 两个用真实候选包，Windows/macOS 四个用合成夹具。
  更换签名对应的文件名、修改可信注释和修改资产字节均被拒绝。deb/MSI 使用 Slint 专用清单键，旧客户端继续按
  原四项选择。证据见 `target/test-artifacts/slint-native-update/`。
- 更新模块 5 项、发布脚本 9 项通过，Linux 最终本地门禁 11 项通过、0 失败、0 跳过。
- 设置内仍需接入格式识别、验证后的下载和安装进度、退出重启及回滚。正式平台签名、真实安装和用户数据验收
  继续按发布门槛执行。

#### 阶段 7 · AppImage 原位安装与启动回滚结果

- 设置页识别实际运行的 AppImage，提供下载进度、取消和安装。以 `APPIMAGE` 解析原文件，核对 `APPDIR` 内的运行入口。
  原地替换前同步写入候选与回滚副本。退出清理完成后释放单实例锁，让目标版本在原生事件循环中确认启动。
  [AppImage 运行时路径](https://docs.appimage.org/packaging-guide/environment-variables.html)
- 隔离 X11 使用两份实际 Slint AppImage、临时本地更新源和一次性密钥。用 FUSE、显式解包参数及 NTFS 中的原包完成升级，
  核对原路径、符号链接、可执行权限、设置、SQLite 历史和重启后新录入的剪贴板。普通独立二进制仍可检查更新。
- 设置页演练中途取消和已签名文件被改动。安装目录限写时保留正在运行的应用和已验签的包，恢复权限后可重试。
  有延时截图时推迟安装，截图退出后使用缓存中的更新。
- 让目标 AppImage 提前退出或保持运行却不发启动确认，均恢复原文件并重新启动旧版。重新打开的面板显示更新失败，
  新旧剪贴板内容和设置可读。更新进程等待确认的期限为 30 秒。
- 更新模块 9 项、最终签名夹具 7 项以及 Linux 本地门禁 11 项通过，门禁 0 失败、0 跳过。
  测试私钥随夹具构建销毁，包摘要见 `build-handoff-fixture.log`，桌面证据见各场景的 `run-handoff.log`，
  本地门禁见 `ci-local-handoff.log`，均在 `target/test-artifacts/slint-appimage-install/`。
  最终正式签名、其他格式及三平台实机结果继续按发布门槛验收。

#### 阶段 7 · deb 系统安装结果

- 更新控制器共用 AppImage 和 deb 的下载、取消、验签和应用退出流程。dpkg 归属、包名、架构和版本匹配后，
  将已验签的文件提交给本机 PackageKit。保留交互授权标志，并在收到事务完成信号后检查 dpkg 的已配置版本。
  [PackageKit 安装本地包](https://www.freedesktop.org/software/PackageKit/doc/method.Client.install_files.html)
- Ubuntu 26.04 容器里用实际 Slint deb 和临时签名完成 6 个场景。验证普通二进制的格式识别、已验签的错包拦截、
  普通用户授权拒绝、管理员升级重启、安装后因截图推迟重启，以及外部已升级时跳过过期安装。成功案例核对新 PID、
  dpkg 版本、设置、原有历史和重启后新录入的剪贴板。拒绝时保留旧进程和验签包。
- 真实系统接口的第一轮应用验证发现 D-Bus 参数编码差异。切到带切片签名的类型化代理后，系统授权拒绝和实际安装
  均按预期完成。测试源只在隔离副本替换发布地址和公钥，临时私钥随构建销毁。
  原始证据位于 `target/test-artifacts/slint-deb-update/` 的 `packagekit-install-probe.log`、`deb-ui-final.log` 和 `native-final/`。
- Ubuntu 22.04 的 PackageKit 1.2.5 在具备桌面 MIME 数据库时，原生事务探针通过管理员安装和普通用户拒绝。
  证据见 `packagekit-jammy-desktop-probe.log`。Jammy 正式 Clippy 安装包和实体桌面授权提示继续按发布门槛验收。
- 更新模块 10 项、共享控制器的 AppImage 回归 7 项通过。每个场景的 `appimage-final.log` 含启动和回滚证据。
  最终 Linux 本地门禁 11 项通过、0 失败、0 跳过。证据见 `ci-local-serial.log`。

#### 阶段 7 · Windows MSI 旧安装接续结果

- 发布的 v0.1.21 MSI 以 `{FD731BCF-0B99-5F17-9EEE-900E4DF2CB97}` 标识升级系列。用相同 WiX 3.11.2 和
  Handlebars 渲染生产夹具时，默认模板生成另一个标识，实际安装在同一目录后仍有两条卸载记录。
  [正式旧版](https://github.com/51hhh/Clippy/releases/tag/v0.1.21) ·
  [Tauri 默认升级标识](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.3/crates/tauri-bundler/src/bundle/windows/msi/mod.rs#L582-L593)
- 修订模板沿用旧标识、主程序组件和文件名。在隔离 Wine 从实际旧 MSI 覆盖到新模板的测试包，原带空格的自定义
  安装目录保留，仅剩新版卸载记录。合成配置和 SQLite 完整，新程序收到 `--open`。QA 夹具保留独立升级标识。
  证据在 `target/test-artifacts/slint-windows-update/` 的 `msi-identity-before.log`、`wix-compile-fixtures.log`、
  `before-upgrade.log`、`candidate-upgrade.log` 和 `upgrade-data-preservation.log`。
- 新版清单的两个 MSI 取包键指向同一签名和文件。发布脚本 9 项通过，Linux 本地门禁 11 项通过，0 失败、0 跳过。
  本地 WiX 夹具只关闭 Wine 下无法完成的 ICE 检查，发布及 QA 打包继续走正常 WiX 校验。
- 故意在结束事务前中断时，Wine 返回 1603，旧注册和程序文件未恢复。保留原 WiX 事务调度，Windows 原生 QA
  新增独立用例复测该失败场景和成功升级。正式签名包、实际应用启动和实机覆盖仍待验收。
  日志见 `rollback-failure.verbose.txt` 和 `rollback-poststate.log`。
  [WiX 事务调度](https://docs.firegiant.com/wix3/xsd/wix/majorupgrade/)
- `09033ca` 的原生 Windows QA 通过了该测试。从官方 v0.1.21 MSI 安装后，故意中断能恢复旧文件和卸载记录，
  正常升级保留自定义目录和数据并传递 `--open`。同一作业还验证了独立 QA MSI 的升级标识。
  [原生 Windows 日志](https://github.com/51hhh/Clippy/actions/runs/46425270467/job/141870497608)

#### 阶段 7 · Windows 应用内安装交接结果

- Windows 更新共用检查、下载、取消、验签和退出入口。NSIS 核对当前用户的安装路径，MSI 核对产品系列和路径。
  有正在执行的录屏、截图或导出操作时保留当前窗口与已下载包。取消下载结束后立刻刷新按钮和状态。
- 临时进程通过父进程句柄等待退出，独立重验签名和包版本，交给现有格式的安装器。MSI 使用 Windows Installer，
  NSIS 用末尾的 `/D=` 指定登记目录。安装后核对版本和目录，取消或失败时尝试启动仍登记的旧版本。单实例锁在
  安装期间阻止另一个 Clippy 启动。下一次启动按进程标记回收暂存文件。
  [Windows Installer 界面](https://learn.microsoft.com/en-us/windows/win32/msi/user-interface-levels) ·
  [NSIS 命令行参数](https://nsis.sourceforge.io/Docs/Chapter3.html)
- 隔离 Wine 使用同一代码的 Windows 探针和一次性测试签名。MSI 与 NSIS 从带空格的原目录完成安装和重启，
  记录确认先退出旧进程再安装，替换程序与签名包内容一致，用户数据标记得到保留。另验证便携入口、取消后重启旧版、
  交接时的文件篡改、已签名错版本包及交接进程崩溃后的回收。六个夹具见
  `target/test-artifacts/slint-windows-update/handoff-validation-final.log` 和各自的 `*-handoff.log`。
- Windows GNU 的 Slint 渲染器和 QA 入口严格 Clippy 通过，未编入录屏后端。更新 crate 的 Windows 目标测试
  6 项通过。首轮 Linux 本地门禁的一项混音测试返回 `AudioCapture(ControlDisconnected)`，单独复测通过，
  随后串行跑完整门禁为 11 项通过、0 失败、0 跳过。日志为 `ci-local-handoff-final.log`、
  `shared-av-isolated.log` 和 `ci-local-handoff-serial.log`。应用内更新的原生 Windows 系统授权、
  安装拒绝、回滚和正式签名包界面继续验收。

- 上一提交 `1aea79a` 的 Windows 原生 CI 在共享录屏测试报两帧背压丢失。该用例持续送合成帧，修改后
  与清单共享测试一起等待首段提交，再送第四帧。继续检查真实共享句柄、零丢帧和文件内容。修订提交
  `5408c31` 的 Windows GNU 会话测试在隔离 Wine 通过 12 项，原生 CI 继续复跑。
  [原生失败日志](https://github.com/51hhh/Clippy/actions/runs/46432247446/job/141894782375)

#### 阶段 7 · macOS 应用内安装与启动回滚结果

- 正式应用走既有关于页检查、下载、取消和安装。按实际正在运行的包与架构取包，在原安装目录旁流式解压并复验
  Minisign。检查签名内发布元数据、主程序架构和 macOS 严格代码签名，再进入交接。只读安装位置提示移到可写目录。
- 退出前持有短期启动锁。应用清理后用 Darwin 原子交换保留旧包，从原路径启动新包；进入事件循环后确认启动。
  提前退出或超时换回旧版。回滚失败时保留旧包的恢复路径。直接交换目录保留备份，无需复制一份旧应用。
  [系统接口](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/rename.2)
- Linux 更新模块 15 项通过，包含签名后篡改、路径和链接拒绝、解压上限、架构和版本核对。Linux 完整本地门禁
  11 项通过、0 失败、0 跳过。双架构更新模块与测试代码在隔离副本关闭 TLS 依赖后通过严格交叉 Clippy，正式依赖
  在 Linux 宿主因缺 Apple SDK 停在 ring 的 C 编译。日志在 `target/test-artifacts/slint-macos-update/`。
- Intel 和 Apple Silicon 安装包 QA 均配置了原生签名夹具。夹具用实际 macOS 编译、签名与归档工具生成测试包，
  通过真实进程验证交换、确认启动、提前退出、超时回滚、权限拒绝以及错误签名。该夹具使用一次性发布签名和
  启动探针。原生测试结果、实际 Slint 安装包的关于页操作、数据升级与 Gatekeeper 首次启动继续验收。

- `a18d3b8` 的 macOS 原生 CI 通过编译检查，在严格 Clippy 因已验签包内联签名触发三个枚举尺寸告警，
  下载消息和安装状态中的最大变体为 288 字节。签名改用堆分配，只在验签成功产生缓存包时分配。
  隔离副本关闭 TLS 后的双架构静态检查通过，编译器布局探针均测得已验签包为 104 字节。Linux 本地门禁
  11 项通过、0 失败、0 跳过。当前提交的原生 CI 继续复跑。
  [原生失败日志](https://github.com/51hhh/Clippy/actions/runs/46437453775/job/141913156131)

#### 阶段 7 · Linux 安装包的预览就绪检查

- `f65d284` 的 Linux 安装包 QA 重开剪贴板后发送 Tab，等待面板达到 780×500 超时。
  本地用独立 X11 和同一 Skia 渲染路径验证就绪条件。空历史下按 Tab 时面板保持 380×500，
  合成 PNG 写入数据库、重新开窗并显示图片行后，按一次 Tab 即达到 780×500。
  [当次 CI 日志](https://github.com/51hhh/Clippy/actions/runs/46410110554/job/141818517015)
- 用例现在等待重开后首屏图片行实际绘制，再发 Tab 并检查原有尺寸和像素。探针位于
  `target/test-artifacts/slint-deb-update/qa-skia-repro/preview-readiness-rendered.log`。
- 修订后的 `./scripts/ci-local.sh` 11 项通过，已有 Skia QA 二进制的串行完整桌面回归通过。
  日志为 `ci-local-qa-readiness.log` 和 `qa-skia-repro/serial/run.log`。
- 一轮并行 Skia 回归在快速输入 `nqacodepreview` 后仍显示上一次的表格结果，窗口状态报存储请求队列已满。
  搜索每次编辑发送历史请求，共用队列容量为 8。照片和回溯位于 `qa-skia-repro/final/`，搜索请求合并另行修复。

#### 阶段 7 · Ubuntu CI 依赖审计

- `b21666e` 的 Ubuntu 22.04 已通过 Rust、原生 OCR 和 X11 回归。作业在冷编译 `cargo-audit 0.22.2` 时
  耗尽 30 分钟预算，依赖审计跳过。 [当次 CI 日志](https://github.com/51hhh/Clippy/actions/runs/46453505405/job/141970101611)
- Ubuntu 现校验并解包 RustSec 同版本的官方 x86_64 musl 二进制，沿用原有审计命令和作业时限。
  按工作流提取的安装脚本通过摘要校验；安装所得二进制在 Ubuntu 22.04 容器报告 `cargo-audit 0.22.2`。
  用当次拉取的 RustSec 公告库扫描当前 `Cargo.lock` 的 1,039 项依赖，退出码为 0，保留已有警告。
  本机首次查询部分 crates.io 撤回状态超时。 [RustSec 官方产物](https://github.com/rustsec/rustsec/releases/tag/cargo-audit/v0.22.2)
- `d556f35` 的 Ubuntu 22.04 作业完整通过，审计工具安装与依赖审计均为 success。
  [Ubuntu 复验](https://github.com/51hhh/Clippy/actions/runs/46461186619/job/141997554445)
- 仓库原生 CI 校验器确认同一个 `d556f35` 上 Ubuntu、Windows 和 macOS 三个检查均为 `completed/success`。
  结果记录在 `target/test-artifacts/slint-native-ci-d556f35/report.md`。 [三平台运行](https://github.com/51hhh/Clippy/actions/runs/46461186619)
- 首次音频格式协商修复 `c1b3559` 和旧 PipeWire 完成序号修复 `f2f1246` 各自在同一提交通过 Ubuntu
  22.04、Windows 与 macOS 的原生检查。校验器输出见 `target/test-artifacts/slint-native-ci-c1b3559/report.md`
  和 `target/test-artifacts/slint-native-ci-f2f1246/report.md`。
  [首次格式协商](https://github.com/51hhh/Clippy/actions/runs/46473027807) ·
  [旧序号兼容](https://github.com/51hhh/Clippy/actions/runs/46474549881)

#### 阶段 7 · 同一提交的 Linux 安装验证与 Windows 产物

- `f2f1246` 的 Linux x64 QA 归档通过包内 SHA-256 和提交标记核对。在干净 Ubuntu 22.04.5 容器用 APT
  实际安装 deb。包内 OCR worker 返回预期文字和四点框，`ldd` 未显示 WebView 依赖。首轮 X11 运行完
  八个夹具，记录 66 条通过断言。旧夹具随后要求两种包的 ELF 逐字节一致，导致退出非零。
  两份 ELF 的 Build ID、`.text` 和 `.rodata` 一致，AppImage 增加了自身的 `RUNPATH`。
- 修正后分别复验两种包。AppImage 在未安装 deb 的独立容器用解包启动模式，通过启动、托盘、设置、快捷键
  截图和随包 OCR。截图为精确像素的 140×100 PNG。deb 复跑时，X11 夹具在文字标注粘贴并确认后
  未观察到选区文字。在相同包上单独再跑两轮主 X11 夹具均通过，偶发触发条件仍待定位。
- 同一安装包又完成 24 轮文字标注追踪。每轮更换剪贴板所有者，取消一次文字框，再粘贴、确认、
  撤销和重做。24 轮全部通过，偶发失败暂未复现。日志见 `linux/caption-trace/run.log`。
- 同一提交的 Windows 原生 QA 作业完成 MSI 的 OCR 资源与烟测，以及基于夹具的旧 MSI 升级和回滚。
  下载的 NSIS、MSI 和清单逐一核对摘要，两个安装器归档完整性检查通过。目标 Windows 10/11
  的真实用户安装、设备和显示矩阵继续验收。
- Apple Silicon 原生 QA 通过更新回滚夹具、包签名检查和 OCR 烟测。已核对 DMG 与 OCR 清单摘要，
  `QA-BUILD.txt` 确认 `f2f1246`、`macos-aarch64`、临时签名和 Core Audio。当前 QA 的最低系统版本是 12.3。
  后续用实际安装验证系统授权和正式入口的 11.0 部署目标。
  [Apple Silicon QA](https://github.com/51hhh/Clippy/actions/runs/46485081613/job/142082362791)
- macOS Intel 同提交 DMG 已通过原生签名检查、OCR 烟测和测试签名更新回滚。下载摘要和
  Core Audio、x64 标记已核对。本次 `f2f1246` 的 Linux、Windows 和 macOS 双架构 QA 包均已生成。
  [macOS Intel QA](https://github.com/51hhh/Clippy/actions/runs/46485081613/job/142103547730)
- 同一 Windows MSI、NSIS 各在新建的 Wine 10.0 前缀完成安装、界面绘制、离线 OCR 和卸载。
  两种安装器落盘的程序摘要相同，均实际绘制 380×500 剪贴板窗口，识字进程返回四点框。
  目标 Windows 10/11 的实机安装继续验收。证据见 `target/test-artifacts/slint-qa-package-f2f1246/windows/installed-wine/`。
- 包标记、摘要和原始日志见 `target/test-artifacts/slint-qa-package-f2f1246/`。
  [同一 SHA 的 QA 构建](https://github.com/51hhh/Clippy/actions/runs/46485081613)

#### 阶段 7 · 正式身份 deb 的贴图与密钥升级

- 用 `f2f1246` 构建 Linux 正式入口，Cargo 树核对 Skia 和原生依赖。候选 deb 使用 `clippy` 包名、
  `clippy-app` 入口和 `com.clippy.app` 数据目录。在独立 Ubuntu 26.04.1 容器从已发布的 `v0.1.21` deb
  通过 APT 覆盖安装，校验实际存在的启动项、快捷键、配置、历史、备份内容与 SQLite 完整性。
- 用真实旧版全局键打开合成图片，再从旧贴图右键菜单保存到工作区。Slint 打开同一条工作区记录，
  显示具有原始颜色的缩略图。数据库和备份中的图片修订 ID、摘要和尺寸一致。
- 用隔离 GNOME Keyring 按旧版服务名和用户名存入合成密钥。Slint 通过随包 OCR 识字，从原配置找到
  本地翻译端点，提交正确片段和密钥并写入翻译历史。应用的配置、SQLite 和升级备份均未包含密钥。
- APT 显式降回 `v0.1.21`。模拟配置与数据库损坏后从 Slint 备份恢复，原贴图、历史和配置可读取，
  旧版还能接收新的剪贴板条目，原 Secret Service 条目也能重新读取。五项断言通过。
- 正式身份候选在本机链接到 glibc 2.43。本次验证对应 Ubuntu 26.04.1，Jammy 正式包和签名客户端更新
  继续按发布矩阵验收。脚本、摘要、日志和合成场景截图见 `target/test-artifacts/slint-production-upgrade-f2f1246/`。

#### 阶段 7 · Ubuntu 22.04 正式包与精简 X11

- 在 Ubuntu 22.04.5 用 Rust 1.98.0 和固定 Skia 归档构建 `f2f1246` 正式入口。最高 glibc 符号为
  `GLIBC_2.35`，依赖树只编入 Skia 渲染器。打包插件在无 FUSE 容器以默认模式启动返回 127，
  传递 `APPIMAGE_EXTRACT_AND_RUN=1` 后生成 AppImage。
- 两种 `f2f1246` 包在无 GTK 的精简 X11 启动失败。运行时跟踪显示找不到 Xcursor，只补 Xcursor 后
  又找不到 Xi。补齐两项后原程序注册托盘。`5f5ae8f` 修正 deb 的声明和 AppImage 的随包运行库，
  `2022cd2` 加入这三项库的许可。三个构建的 Rust 二进制摘要相同。
- 在干净 Ubuntu 22.04 安装 `2022cd2` deb，完成从发布版 `v0.1.21` 的升级与回滚。旧版设置、
  快捷键、历史和贴图保留，随包 OCR 正常识字，本地翻译读取原 Secret Service 条目。模拟损坏后旧版可从备份恢复，
  并接收新剪贴板条目。复验使用临时密钥及本机翻译端点。
- `2022cd2` AppImage 在无系统 Xcursor、Xi 和 Xrender 的 X11 环境启动。进程映射确认三项库来自
  解包后的 AppImage。另在未安装 deb 的容器验证托盘、设置、快捷键截图、140×100 PNG 像素和随包离线 OCR。
- 安装 `2022cd2` deb 后，隔离 X11 连续五次静置 60 秒的进程树总 PSS 为 **20.63–21.20 MiB**。
  每轮只有一个进程，且没有开窗。最终候选的真实桌面 PSS、FUSE 启动与签名客户端升级仍需验收。
- 复现、修复脚本和结果见 `target/test-artifacts/slint-jammy-x11-runtime-5f5ae8f/` 和
  `target/test-artifacts/slint-jammy-x11-runtime-2022cd2/`。`2022cd2` 已启动同提交的新版 CI 和 QA 包构建。
  [三平台门禁](https://github.com/51hhh/Clippy/actions/runs/46503329091) ·
  [QA 构建](https://github.com/51hhh/Clippy/actions/runs/46503338007)

#### 阶段 7 · `2022cd2` 候选的桌面、FUSE 与识字复验

- Ubuntu 22.04 的本地完整门禁 11 项通过，0 失败，0 跳过。隔离 GNOME 用同一 deb 候选保留了日历、
  快速设置、概览和托盘菜单，纯 Wayland 的 1080p 和 4K 各五次首次、十五次热态均收到完整等像素 PNG。
  见 `target/test-artifacts/slint-jammy-x11-runtime-2022cd2/logs/jammy-ci-local.log` 和
  `target/test-artifacts/slint-gnome-runtime-2022cd2/report.md`。
- 同机隔离 GNOME 交替测试 v5 和候选，1080p 与 4K 共 200 次复制和保存，输出均与同场景参考逐像素一致。
  4K 热态从按键到首次框选成立的 P95，保存从 1325.8 降至 320.0 毫秒，复制从 1183.4 降至 323.0 毫秒。
  保存终点为 ext4 上的完整 PNG。4K 末段短时并行了一次隔离启动诊断。实机显示器、旋转和混合 DPI 继续验收。
  见 `target/test-artifacts/slint-v5-runtime-2022cd2/report.md`。
- Ubuntu 26.04 宿主的隔离 X11 实际 FUSE 启动了正式身份 AppImage。测试进程关闭 AppImageLauncher 整合提示，
  从挂载点加载了三项随包 X11 库，托盘、设置、快捷键截图以及退出后卸载均通过。GitHub 同提交 Linux QA
  归档的外层摘要和包内清单匹配，QA AppImage 同样通过 FUSE 验证，并核对了 X11 随包许可。
  见 `target/test-artifacts/slint-fuse-runtime-2022cd2/` 和 `target/test-artifacts/slint-qa-package-2022cd2/linux/`。
- 从 deb 读取随包 OCR worker，复测五组 23 张固定语料。浏览器 UI 四张的行框 Hmean 为 85.56%，原始 CER
  为 16.58%，四向组文字全部正确。长文档首次、热态 P95 分别为 1373.2、1187.5 毫秒，回包时 worker PSS
  最高 428.8 MiB。关闭输入后各 worker 正常退出。此处使用原始行框，界面段落、实际翻译服务和其他平台继续验收。
  见 `target/test-artifacts/slint-ocr-2022cd2/report.md`。
- 实机 GNOME 检查时处于锁屏且托盘服务未注册，五轮 PSS 尚未开始。测量脚本已在退出旧版前检查其托盘。
  独立 D-Bus 验证托盘缺失时提前返回，并在托盘可用时验证旧版正常退出、重启和重新注册。
  见 `target/test-artifacts/slint-idle-preflight-2022cd2/`。

#### 阶段 7 · 同提交原生门禁与旋转屏问题

- 仓库校验器确认 `2022cd2` 在 Ubuntu、Windows 和 macOS 三项原生 CI 全部通过，日志见
  `target/test-artifacts/slint-native-ci-2022cd2/report.md`。 [三平台 CI](https://github.com/51hhh/Clippy/actions/runs/46503329091)
- 同提交 Windows QA 的外层归档与内层安装器、OCR 清单摘要匹配。MSI 和 NSIS 各在新 Wine 10.0 前缀安装；
  落盘的程序摘要一致，均绘制 380×500 剪贴板窗口，随包 OCR 返回正确文字与四点框，卸载均移除了程序。
  Apple Silicon 的原生 QA 检查通过，下载的 DMG 与资源清单摘要匹配，最低 QA 系统版本标记为 12.3。
  Windows 和 macOS 的目标实机继续验收。原始证据在 `target/test-artifacts/slint-qa-package-2022cd2/`。
  [Windows QA](https://github.com/51hhh/Clippy/actions/runs/46503338007/job/142146921581) ·
  [Apple Silicon QA](https://github.com/51hhh/Clippy/actions/runs/46503338007/job/142146921223)
- 同一 deb 在独立 GNOME 50.1 使用 1× 横屏和 2×、90° 旋转的副屏。快捷键到达后，一次跨屏选择预期 800×640，
  实际输出 113×640。另一次竖屏单屏选择预期 380×400，实际得到来自横屏图案的 406×201 PNG。合成器记录的
  指针坐标正确，Wayland 追踪显示覆盖层在申请指定输出的全屏后，曾进入另一输出。只改初始逻辑尺寸仍可复现。
  测试夹具、参考图、实际 PNG 和协议日志在 `target/test-artifacts/slint-gnome-mixed-2022cd2/`。

- 修复版在 Winit 原生窗口创建前指定目标屏的全屏属性，Wayland 尺寸交由合成器确定。像素裁剪识别整数源像素的
  归一化值，保留真实小数边缘的向外取整。相同 GNOME 布局的三个独立会话各跑四项，800×640 跨屏正向复制、
  保存、反向复制以及 380×400 竖屏复制均与独立参考逐像素一致。日历、快速设置、概览和托盘的截图也复验通过。
  原始差异、修复版源码摘要与输出在 `target/test-artifacts/slint-gnome-mixed-2022cd2/placement-exact/`。
  Ubuntu 22.04 完整本地门禁 11 项通过，0 失败，0 跳过。实体显示器、热插拔和其他 Wayland 桌面仍按发布清单验收。

#### 阶段 7 · Sway 旋转和镜像双屏

- 在 Sway 1.11 使用 1× 横屏和 2×、90° 旋转的副屏，`7b27d2f` 的两块截图覆盖层均在正确显示器上。
  跨屏选区预期 800×640，实际保存 1067×853。协议日志显示副屏逻辑尺寸为 600×800，而
  screencopy 返回的是 1600×1200 原始方向帧。
- 单输出帧按 Wayland 输出变换还原展示方向，再用原生像素交给覆盖层和裁切。隔离 Sway 复测六种旋转或镜像
  组合、单独水平镜像和正常方向，每种均验证跨屏保存、跨屏两向复制和副屏单屏复制，共 32 张 PNG 逐像素一致。
  隔离 GNOME 的同类四项复测通过。Ubuntu 22.04 完整本地门禁 11 项通过，0 失败，0 跳过。
  原始基线、像素、构建摘要、夹具和日志见 `target/test-artifacts/slint-sway-orientation/`。
  实体显示器热插拔、KDE 旋转屏以及其他桌面的安装包按发布清单继续验证。

#### 阶段 7 · KDE Portal 旋转屏

- 独立 KWin 6.6.7 的 OpenGL 虚拟输出配置为 1× 横屏和 2×、90° 旋转的副屏。原生 KDE 选屏器
  选中 `Virtual-1` 后，Portal 回传逻辑位置 `(1280, 180)` 和大小 `400×640`。`d736752` 随后显示
  “ScreenCast capture on a rotated display is unavailable”。同版本选择横屏能复制正确的 170×140 PNG。
- KDE 路径按旋转后的原生像素尺寸协商 PipeWire，并保留授权时的输出方向供后续任务校验。候选在副屏
  正确全屏，复制和保存的 340×280 PNG 与独立参考逐像素一致，横屏复制复测也通过。GNOME 与 Sway
  各四项旋转屏截图回归通过。
- 同一副屏上的手动长截图打开了控制器，也能保存首帧。背景滚动 33 逻辑像素后点 Add frame，
  控制器重新显示并提示未加入新帧，保存仍为 340×280，预期拼接后为 340×346。追加时机和帧匹配
  仍需区分。录屏、实体显示器与热插拔继续按发布清单验收。
- 把夹具换成可区分相邻位置的四像素纹理后，控制窗覆盖选区和移到横屏两组均通过手动追加。滚动
  32 逻辑像素后的 340×344 PNG 与参考逐像素一致。原低纹理对照明确返回纹理不足。
- 证据保存在 `target/test-artifacts/slint-kde-rotation/`，包括原生选屏回执、参考图、输出和长截图复现。

#### 阶段 7 · KDE 区域录屏首帧与继续录制

- `c1000c4` 的正式 Linux 入口在上述隔离 KWin 的旋转副屏成功录制并导出 340×280 VP9。解码后，
  默认动画下首帧仍有黑色淡出，稳定区域 RGB 平均绝对误差为 99.75。关闭动画后首帧误差降至 1.14，
  两组续录仍只输出旧画面。暂停期间展示的测试画面在续录前已撤回。
- PipeWire 帧日志确认续录后收到了含新画面的帧，帧头时间却早于本次画面变化约 468 毫秒，被录屏当前时间下界丢弃。
  KWin 的显示器流以最近一次输出呈现时刻填写帧头。 [KWin 输出时钟](https://github.com/KDE/kwin/blob/v6.6.7/src/plugins/screencast/outputscreencastsource.cpp#L101-L104)
- KDE 持续采集等选区窗口关闭动画结束后重接同一授权节点。只对 KWin 的该输出流记录收到帧的单调时刻，
  已有授权和选区关闭的帧头检查仍有效。默认、双倍及关闭动画的同一录制场景均通过。首帧平均误差为 1.14，
  续录画面出现且暂停画面未混入。原件与导出逐字节一致，分段摘要与清单一致，编码包顺序一致。每次只授权一次，停止后关闭
  Portal 会话并释放线程。旋转屏截图复制与手动长图追加再次逐像素通过。
- 同一源码的 GNOME 与 Sway 各四项截图像素回归通过，Ubuntu 22.04 完整本地门禁 11 项通过、0 失败、0 跳过。
  记录位于 `target/test-artifacts/slint-kde-recording-c1000c4/`。实体 KDE 和实际音源的 30 分钟同步仍待验收。

#### 阶段 7 · QA 依赖下载与 Intel 安装包

- `2022cd2` 的 Intel Mac 原生 QA 作业通过，下载的 ZIP、x64 DMG 和 OCR 清单均通过摘要核验。
  QA 元数据标记 Slint 1.19.0、FemtoVG、最低 macOS 12.3 和 ad-hoc QA 签名。实际 Intel Mac
  安装和稳定渠道签名仍待验收。 [Intel QA](https://github.com/51hhh/Clippy/actions/runs/46503338007/job/142173429611)
- Linux Jammy 和 Apple Silicon 的两次 QA 构建分别在获取固定 libvpx Release 归档时收到 HTTP 618。
  受影响的下载现在用一个新 URL 重新请求一次，解包仍要求同一个固定 SHA-256。Jammy 的实际构建脚本
  通过正常响应、618 恢复、摘要错误、404 和重复 618 五个定向用例。用新 URL 实际下载两份上游归档，
  摘要均匹配。包含 KDE 修复和下载重试的源码通过 Ubuntu 22.04 完整门禁，11 通过、0 失败、0 跳过。
  [Linux 失败作业](https://github.com/51hhh/Clippy/actions/runs/46521541115/job/142211340576) ·
  [Apple Silicon 失败作业](https://github.com/51hhh/Clippy/actions/runs/46516206706/job/142192379154)
- `d736752` 的三平台常规原生检查通过，Intel Mac QA 在获取固定的 ONNX Runtime 源码时连接被重置。
  最终 QA 包按当前提交继续复验。原始数据见 `target/test-artifacts/slint-qa-package-2022cd2/macos-x64/`
  与 `target/test-artifacts/slint-qa-libvpx-618/`。 [原生 CI](https://github.com/51hhh/Clippy/actions/runs/46521534437) ·
  [Intel Mac 源码准备](https://github.com/51hhh/Clippy/actions/runs/46521541115/job/142211339908)

#### 阶段 7 · macOS OCR 构建工具下载

- `c1000c4` 的 Apple Silicon QA 在配置固定 ONNX Runtime 1.24.2 时，CMake 下载 `protoc 21.12` 通用
  ZIP 收到 HTTP 618。该归档的 SHA-1 与固定 ONNX Runtime 源码中的依赖清单匹配，并在本项目记录固定 SHA-256。
  [Apple Silicon 构建日志](https://github.com/51hhh/Clippy/actions/runs/46528155512/job/142234655246) ·
  [上游固定依赖清单](https://github.com/ROCm/onnxruntime/blob/058787ceead760166e3c50a0a4cba8a833a6f53f/cmake/deps.txt#L46)
- 共用 OCR 打包脚本先获取并校验同一份归档，仅在 HTTP 618 时申请一次新下载地址。解出的构建工具通过
  `FETCHCONTENT_SOURCE_DIR_PROTOC_BINARY` 交给上游工程。两架构均按既定 11.0 目标生成 ORT 库。
- 8 个定向用例覆盖缓存复用、HTTP 618 恢复、摘要错误、错误重试上限和两架构 CMake 参数。用实际官方归档核对
  Intel 与 ARM64 两个 Mach-O 切片。在本机 CMake 4.2.3 用固定上游逻辑复现归档不可用，改用本地
  路径后配置通过，解析出的工具摘要与归档一致。双架构原生 DMG 与包内识字烟测继续验收。
  修复候选的 Ubuntu 22.04 完整门禁 11 项通过、0 失败、0 跳过。更新后的脚本也核对了 `c1000c4`
  的 Intel OCR 准备归档和 Linux deb、AppImage 的资源清单。Linux 两种包的 worker 对正向和旋转样图
  返回相同文字及四点坐标。证据在 `target/test-artifacts/slint-macos-protoc-f01abb5/`。
  [上游 CMake 入口](https://github.com/ROCm/onnxruntime/blob/058787ceead760166e3c50a0a4cba8a833a6f53f/cmake/external/onnxruntime_external_deps.cmake#L113-L128)

#### 阶段 7 · Slint AppImage 的宿主 PipeWire

- 在不启用 XWayland 的 GNOME 50.1 会话用 FUSE 启动 Ubuntu 22.04 构建的正式身份 AppImage。
  六次截图请求都抵达应用，Mutter 采集因 PipeWire 上下文创建失败而没有建立覆盖层。包内有构建机
  的 PipeWire 客户端，宿主有自己的配置和 SPA 插件。
- 使用同一应用 ELF 对照，仅在 AppImage 排除构建机 PipeWire 和 SPA 库。实际进程加载宿主
  PipeWire 1.6.2。普通截图两次与日历、快速设置、概览、托盘菜单各一次均逐像素等于参考图，
  从托盘退出后 FUSE 挂载释放。正式和 QA 打包都加入排除项及包内检查。隔离测试和包摘要见
  target/test-artifacts/slint-appimage-host-pipewire/，实体多屏和其他桌面继续按发布清单复验。

## Acceptance Criteria

- [ ] Linux 的 GNOME Wayland、X11、KDE/其他受支持 Wayland，以及 Windows 10/11、macOS Intel/Apple Silicon，
  各自用真实安装的同 SHA 包覆盖托盘、快捷键、剪贴板、设置、截图、贴图、长截图、OCR/翻译及可用录屏能力。
  每行记录自动回归、真实系统测试、平台限制和证据路径。
- [ ] 1080p/4K 冷热比较从按键到覆盖层可交互与从确认到成功复制/落盘。核对 v5 的 P95、菜单保留率、编码
  次数和输出像素。各平台核对多屏缩放及旋转。长截图回归现有输出评分、内存预算和任务取消。
- [ ] OCR 固定模型、语料与硬件，分别记录真实几何、文字、段落顺序、首张/热态 P95、峰值与退出回落。
  验证已授权翻译服务、段落点击、跨比例显示、取消和较长译文的侧栏承接。
- [ ] 录屏所有已声明的音源用实际设备测试，记录 30 分钟时钟/漂移、设备拔出、关闭播放、残留进程和分段恢复，
  比对导出文件与有效原件。干净安装展示随包可用的 OCR、回放与权限状态。
- [ ] 最新 `./scripts/ci-local.sh` 完整通过。Ubuntu `Check (ubuntu-22.04)`、Windows
  `Native Check (windows-latest)`、macOS `Native Check (macos-latest)` 在同一发布 SHA 成功。
  使用 `scripts/qa/measure-slint-idle.py` 复测真实桌面的五次 60 秒进程树总 PSS。确认正式运行进程和包内依赖
  符合 Slint 发行合同。 [门禁脚本](../../../scripts/ci-local.sh) · [内存脚本](../../../scripts/qa/measure-slint-idle.py) · [平台人工 QA](../../native-qa.md)
- [ ] 从最新版稳定 Tauri 实际安装升级，复查数据、设置、快捷键、贴图、密钥引用和应用身份。模拟失败后恢复备份，
  校验旧安装器消费的资产格式、签名和更新清单。核对 v0.1.x 后续维护发版。
  [Tauri updater 合同](https://v2.tauri.app/plugin/updater/) · [Linux 升级测试入口](../../../scripts/qa/slint-linux-upgrade.py)

## Out of Scope

独立维护事项包括 v0.1.x 新功能、SQLite schema 升级、协作同步协议及更新服务换代。
公式结构识别、复杂背景擦除、通用跨平台零拷贝和新硬编格式属于各自有基准的后续功能提案。
