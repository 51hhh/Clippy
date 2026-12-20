# Clippy 当前架构

## 迁移边界

- `apps/legacy-tauri/` 是 v0.1.x 的完整产品实现，固定使用 Tauri 2.12.4；迁移期仍负责现有功能与
  必要的小修、安全修复。
- `apps/slint/` 是 v2.0.0+ 的主应用入口，固定使用 Slint 1.19.0。生产版与 QA 版是两个显式宿主入口，
  共用同一 Slint 应用库；已实现剪贴板监听与 SQLite/FTS5 列表/预览、敏感条目隔离、左侧内嵌编解码侧栏与
  主面板键盘路由（`w/s`、`Space`/`1-9`/`0`、`` ` ``、`Ctrl+P`、`Ctrl+Enter`）、托盘与全局快捷键（含托盘级
  最近可贴图 `Ctrl+2`）、启动器、截图（A1 单行极简 + 按需子栏 + `Style & options` 融合浮窗 + 纯像素吸附与 `R0..R32` 圆角探测/去色边）/桌面穿透长截图/录屏、净图区 1:1 原位 Pin 工作区（拆离式 `PinEditBarWindow` / `PinAdjustmentsWindow` 零抖动编辑）与三端统一 `UnifiedAnnotationBar`（17 项界面工具 + 历史 `Step` 渲染兼容与 `CanvasAdjustmentsPopover`）、三分页 OCR/表格工作区与 `FormulaWindow`（[formula.slint](../apps/slint/ui/formula.slint)）、独立双栏翻译/Markdown/历史工作台 `ToolsWindow`，以及除暗色截图遮罩层外覆盖 15 扇桌面窗口与
  浮动条的统一组件库（`WindowFrameBorder`、`StatTile`、`SelectableCard`、`PanelSectionHeader`、`SearchField`、
  `StatusBanner`）与 6 主题实时同步（`sync_open_window_themes`），并在渲染与空闲周期执行字体页/堆页回收；
  Windows / macOS 原生运行与 CI 门禁仍待远端原生 runner 验证。
- `crates/clippy-core/` 承载剪贴板模型、产品标识、共享配置领域以及 UI 无关的本地编解码套件 `codec`
  （21 项转换、可逆映射与智能识别）。`config` 拥有 `AppConfig`、默认值、
  版本迁移、JSON 编解码及“持久化后应用、失败时补偿”的提交协议；它不持有文件路径、权限、窗口或
  UI 类型。legacy 通过原模块重导出保持调用路径，并只保留私有文件适配器与 Tauri 副作用；Slint
  可直接消费同一模型、编解码与配置协议，不依赖 Tauri 或 Slint 运行时。
- `crates/clippy-platform/` 保存部署身份和后续系统适配边界，不依赖任何 UI 框架。生产身份保持现有
  平台 ID，Slint QA 使用独立的 app/data/single-instance/shortcut namespace。`qa-build` 只开放
  QA 可执行目标，具体身份由两个入口显式传给共享应用库，避免 Cargo feature 合并让生产入口误用
  QA 身份。
- `crates/clippy-storage/` 是 SQLite/FTS5 适配器，拥有现有 schema、迁移、搜索、归档、图片修订与
  Pin 工作区持久化。连接只由有界队列后的专用线程持有，Slint 事件循环不持有 `Connection` 或
  `Arc<Mutex<_>>`；请求带 generation，后续搜索可丢弃过期响应而不用阻塞 UI。
- 根 `Cargo.toml` / `Cargo.lock` 统一解析两套 Rust 入口、共享核心、平台边界与 vendored patch；
  `default-members` 只包含 core/platform/storage/Slint，普通 `cargo` 命令不会编译 legacy。后续业务能力按
  `SLINT-UI-MIGRATION-01` 继续下沉到 UI 无关 crate，不能把 legacy 的 Tauri/WebView 调用复制进
  Slint 正式路径。

## Slint 原生平台接口

`apps/slint` 持有面板、录屏会话和退出顺序。`app/host.rs` 接管 Winit 传输与激活令牌、窗口置前聚焦与注意力提示、托盘恢复事件和原生文件选择器。`clippy-platform` 按能力提供公共入口，按目标系统编译私有适配器。Linux 在运行时选择 X11 或 Wayland，显式会话类型优先于显示环境变量。设置页从 `capabilities::Capabilities` 与实时 `paste::PermissionState` 取得后端和接口状态。`clippy-storage` 执行 SQLite 迁移、分页和升级快照清理。安装包、签名与更新入口由发布工作流维护。

| 平台 | 单实例与数据目录 | 截屏、长截图与录屏 | 快捷键与托盘 |
|---|---|---|---|
| Windows | 兼容 Tauri 的会话 mutex 和激活窗口，共用数据目录文件锁，更新助手安装期间也持锁 | xcap 冻结帧，持续采集使用 WGC 及冻结时的显示器 ID，取消时唤醒帧等待 | 原生全局快捷键。Win32 隐藏顶层窗口接收 `TaskbarCreated`，Slint 在事件循环恢复托盘 |
| Ubuntu X11 | 会话 D-Bus 兼容旧版激活接口，共用数据目录文件锁 | 冻结时绑定 RandR 输出，持续采集核对身份、输出成员与区域几何 | 原生全局快捷键。通过 StatusNotifierWatcher 恢复托盘 |
| Ubuntu Wayland | 同一会话 D-Bus 与数据目录文件锁 | 冻结选区使用 Mutter、wlroots screencopy 或 XDG ScreenCast/PipeWire。Portal 会话随选区交接 | GNOME 设置与扩展或 GlobalShortcuts Portal。通过 StatusNotifierWatcher 恢复托盘 |
| macOS | 兼容 Tauri 的 Unix socket，共用数据目录文件锁 | CoreGraphics 冻结帧，ScreenCaptureKit 按 `CGDirectDisplayID` 打开持续采集，并兼容旧系统的截图接口 | 原生全局快捷键与系统菜单栏 |

正式宿主先协调平台单实例，再持数据目录锁加载配置和 SQLite。当前仓库中的 Tauri 入口也持同一文件锁。已经安装的旧二进制通过原有平台协议协调，QA 使用自己的身份和数据目录。Windows 和 macOS 的显示器名称继续用于界面与诊断，重新打开持续采集时核对冻结帧的原生 ID 和几何。详细的验收范围见 [SLINT-PLATFORM-COMPAT-01](superpowers/specs/2026-12-03-native-platform-compatibility.md)。

冻结帧带有可转移的 `CaptureOutput`。宿主提交归一化坐标，平台生成选区并保存原生身份及授权。录屏和长截图共用 `RegionReader`，像素和采集时间交给业务层。长截图自 `LS-PASSTHROUGH-01` 起全面采用桌面穿透 + 用户驱动被动实时流式拼接路径（[2026-12-08-longshot-desktop-passthrough.md](superpowers/specs/2026-12-08-longshot-desktop-passthrough.md)，v2.0 已移除自动滚轮注入逻辑）：选区后立即归还桌面控制权，通过 `clippy-platform::longshot_border` 绘制零 Slint 选区外侧细框（X11 `x11rb override_redirect`、Win32 无阴影分层窗 + `WDA_EXCLUDEFROMCAPTURE`、GNOME Shell 扩展 v10 `St.Widget` / `PrepareWindowPlacement` / `GetWindows` / 无密 `ShellHelperReady`），并以非激活紧凑悬浮条 `LongshotHudWindow` + O(1) 侧边视口预览 `LongshotPreviewWindow`（按 `WindowExclusionCapability::Native` / `GeometryOnly` / `TrayAndShortcutsOnly` 避让或原生排除，无安全空间时退回托盘及截图快捷键收尾）驱动 `clippy-capture` 四阶段 `LongshotStreamTracker`（`registration.rs` 紧凑 `DiffRoi` + 1D 方向梯度投影 ZNCC + 2D 相位相关 + `D(p)||D(q)` 有效变化像素掩码配准）与中点防重影接缝合成。快捷键共用 `Shortcuts::rebind`，完成方式和注册回滚由后端决定。后台探测仅查询已在线的 Portal 接口及版本，授权由相应的交互流程发起。维护入口及测试见 [SLINT-PLATFORM-ARCH-01](superpowers/specs/2026-12-03-platform-backends.md)。

剪贴板与粘贴通过公共接口交给系统实现。Windows 监听 Win32 剪贴板变化并核对前台窗口，Ubuntu Wayland 复用 Portal 授权，macOS 使用 NSPasteboard 的变更计数和系统辅助功能权限。`clippy-private-files` 管理 Windows DACL、Unix 所有者权限和原子文件替换。存储直接依赖这个库。更新统一验证签名，再按 Windows MSI/NSIS、Ubuntu deb/AppImage、macOS 应用包执行安装交接。参见 [clipboard](../crates/clippy-platform/src/clipboard.rs)、[paste](../crates/clippy-platform/src/paste.rs)、[clippy-private-files](../crates/clippy-private-files/src/lib.rs) 和 [clippy-update](../crates/clippy-update/src/lib.rs)。

### Slint v2.1 共享 Crate 新增引擎边界

| 模块 | 核心文件 | 职责 |
|---|---|---|
| `clippy-capture` | `redact.rs`, `corner_detect.rs`, `region_detect.rs`, `latex_preview.rs`, `project.rs` | 本地 OCR 敏感凭据/键值探测 (`detect_sensitive_regions`)、2D L 型像素弧拟合探测窗口圆角 (`R0..R32`) 与 `decontaminate_window_corners` 边缘去色边、纯像素四向射线组件吸附、`DocumentWatermark` 与 `Annotation::Step` 兼容渲染、以及纯 Rust LaTeX AST → SVG → `resvg` 光栅预览（带 `LatexPreviewFontDb` 缓存与 `MAX_AST_DEPTH = 64` 递归上限） |
| `clippy-vision` | `table_recovery.rs`, `formula.rs`, `layout_rules.rs` | `strict_table_probe` 多行 3+ 列表格重建、GFM Markdown + TSV 双导出、`find_ink_bearing_empty_cells` 空白格检墨与越界保护重裁合并、`preprocess_formula_image`（深底反色 + `Lanczos3` 缩放 + 对称白边）、`wrap_latex`（含 `\[...\]`）与本地 OCR 公式启发式回退 |
| `clippy-translate` & `cf-translate` | `providers/openai_compatible.rs`, `workers/cf-translate/src/{handler.js,models.js}` | `recognize_formula_vision` 返回 `FormulaVisionResult`（实际模型/alias/重路由/降级标识）；CF 网关采用 Bearer-only `/v1` 鉴权（旧 `/s/<token>/v1` 返回 `410 Gone`），放行 4 MiB 多模态 `/v1/chat/completions`、`image_url` 仅限 `data:image/(png|jpeg|webp);base64` 并剥离 `detail` 字段、纯文本模型自动改道视觉模型及 `llama4-scout` 等视觉降级链 |

下面的领域与调用链描述 legacy v0.1.x 实现。Slint 的功能接入见迁移规格和功能矩阵。

## legacy v0.1.x 技术边界

- 主窗口：vanilla HTML/CSS/ES modules，保留稳定的剪贴板高频交互。
- Pin、截图覆盖层、长截图控制器、图片查看器与主窗口局部面板：React + TypeScript 功能岛。
- 系统资源：Rust/Tauri 拥有剪贴板、数据库、窗口、截图帧、Portal 会话、Pin 数据、密钥和网络请求。
- IPC：业务模块只依赖 `apps/legacy-tauri/frontend/js/api.ts` 公共 facade；
  `apps/legacy-tauri/frontend/js/api/*.ts` 的登记领域模块持有 Tauri 调用边界，`ipc-types.ts`
  对齐 Rust serde 字段。

## 核心调用链

```mermaid
flowchart LR
  Clipboard[系统剪贴板] --> Watcher[ClipboardWatcher]
  Watcher --> Storage[StorageEngine]
  Storage --> ClipEvent[clip-added / clip-removed]
  ClipEvent --> Api[api.ts facade]
  Api --> MainUi[主窗口列表与预览]

  Shortcut[快捷键 / 托盘] --> Capture[CaptureManager]
  Capture --> Backend[平台截图后端]
  Backend --> Overlay[capture-overlay]
  Overlay --> CaptureOutput[复制 / 保存 / Pin]
  Overlay --> Longshot[longshot-controller]
  Longshot --> CaptureOutput

  Image[剪贴板图片] --> ViewerManager
  ViewerManager --> ViewerProtocol[viewer-image 协议]
  ViewerProtocol --> ViewerTools[viewer 工具栏]
  ViewerTools --> ViewerOutput[OCR / 扫码 / 取色 / 绘制 / 输出]
```

三条链分别覆盖剪贴板入库、截图输出和图片查看器。窗口、数据库、剪贴板与文件副作用由 Rust
拥有；WebView 只持有交互状态和受版本约束的操作文档。任何新入口都应先确定它属于哪条链、由哪个
领域所有者串行化状态，再增加 IPC。

## `AppState` 领域所有权

`AppState` 是 Tauri managed state 的组合根，不是业务逻辑所有者。它只装配以下领域 bundle；字段
清单以对应 owner 类型为准，避免在文档中复制一份会快速过期的结构体定义。

| 领域 | 所有者 | 组合根持有的内容 |
|---|---|---|
| 剪贴板与持久化 | `StorageEngine`、`ClipboardWatcher`、`AppConfig` | 数据库、监听器生命周期、配置与默认保存目录 |
| 主窗口 | `window_controller`、`app/window_events` | 显隐转换、侧栏可见性、位置 debounce |
| 截图与长截图 | `CaptureManager`、`CaptureModeGate`、`LongshotLifecycle`、`LongshotControllerRegistry` | 单一截图会话、模式互斥、像素生命周期与控制窗 registry |
| Pin 与查看器 | `PinManager`、`PinOriginRegistry`、`ViewerManager` | 图片快照、窗口生命周期、来源位置与串行转换锁 |
| 自动化与服务 | `PasteManager`、`TranslationService`、`app/shortcuts` | 自动粘贴、翻译、快捷键暂停/恢复/失败状态；Linux 另持 Portal worker |
| 类型化动作 | `ActionRuntime`、`actions/adapters` | 静态目录、调用窗口权限、一次性句柄、请求槽代次与取消；Launcher 图片快照、完成结果和根安全身份仅在后端短期持有；领域算法仍由原 owner 持有 |

原生自动长截图的owner与锁外lease共享可撤销输入许可（`WIN-LONGSHOT-INPUT-CANCEL-01`）。
取消先撤销许可并使manager lease失效，再结算已进入的同步输入调用；抓帧、settle及图像处理在输入锁外。
指针移动、窗口激活、滚轮与RAII恢复共用许可；新会话独立，Wayland保留原Portal取消。
该协议不撤回OS队列事件，真实系统行为仍需单独验收。

命令 adapter 可以借用这些 owner，但不得把领域状态机重新实现在 `commands.rs`。跨领域动作由薄组合层
按固定顺序调用 owner，并由 characterization test 固定事件、错误码和副作用顺序。

## 后端模块

| 模块 | 职责 |
|---|---|
| `lib.rs` / `app/` | `lib.rs` 组装 Tauri builder、managed state 和快捷键后端；GNOME Wayland 使用 gsettings/D-Bus，非 GNOME Wayland 使用 GlobalShortcuts Portal，X11/Windows/macOS 使用 Tauri 原生插件。`app/` 管理开发自启防护、WebKit 诊断、托盘、快捷键动作和窗口事件；托盘菜单文案取自 `i18n.rs`，`config-changed` 同时刷新图标（主题）与菜单文案（语言） |
| `commands/` | 按 clipboard/settings/tmux/capture/OCR/URL 拆分薄 IPC 命令 |
| `actions/` | `PX-ACT-01` 静态动作合同、请求槽运行时、复用既有领域服务的适配器，以及独立 Launcher 窗口宿主。Launcher 只展示当前窗口获授权且能构造可信输入的动作；后端冻结选中/最新历史图片并签发窗口独占引用，完成节点按精确 handle 短期保存 OCR/译文。组合只从该节点派生正文并继承根安全身份，不接受路径、URL、前端像素或回传正文作为捷径；敏感根不能进入联网翻译，provider 调用前还按内容哈希复核数据库状态。 |
| `platform/` | 操作系统、会话、桌面环境与能力状态的单一事实源。Linux Wayland 额外记录 `DISPLAY` 是否表明 XWayland 可用，并分别从 `org.freedesktop.portal.Desktop` 读取 GlobalShortcuts、RemoteDesktop、Screenshot、ScreenCast 的 `version` 属性；服务或具体接口缺失与“接口存在但需用户授权”是不同 reason code。`get_platform_info` 与截图诊断复用同一份结构，业务和前端不得自行猜测。 |
| `clipboard_watcher.rs` + `clipboard_watcher/*` | 主轮询与去重协调；内容分类、写入重试和 tmux/inotify 监听各自隔离。文本与 HTML 在哈希、去标签和入库前均执行 1 MiB UTF-8 字节预算，tmux 文件读取也只取预算加一字节。**入库只有 watcher 这一条路径**——`writer.rs` 的三个写入口只管写系统剪贴板，写完敲 `wake::nudge()` 让轮询等待当场结束（`wake.rs` 的条件变量 + 待处理标记），所以自己复制的内容也是几毫秒内进历史，而不是最多等满 500 ms。别让写入方自己 `insert_clip`：watcher 哈希的是它自己从剪贴板 RGBA 重编的 PNG，字节对不上就会在 500 ms 后被再插一条 |
| `paste/mod.rs` | 自动粘贴协调器、后端选择、Copy-only fallback 和稳定状态契约 |
| `paste/portal.rs` / `x11.rs` / `token_store.rs` | Portal 会话与授权状态机、X11 窗口恢复与输入、私有 restore token 持久化 |
| `window_controller.rs` | 主窗口 work area、logical/physical 尺寸与位置约束；设置窗口的开窗入口（托盘与 IPC 共用一份几何与标题）。设置页使用无原生装饰的可调整大小窗口，关闭仍由 settings command 先恢复快捷键再销毁，不能直接调用原生 `close()` 绕过该协议。Linux 主窗口存在时，设置 WebView 在主线程通过 `with_related_view` 复用主 WebProcess；句柄不跨线程，等待有两秒上限，主窗口缺失才回退独立 builder。Windows/macOS 保留独立进程路径 |
| `i18n.rs` | 托盘菜单与 Rust 侧窗口标题的静态文案；语言解析与前端 `i18n.js` 同规则（显式值优先，`auto` 看 `LC_ALL`/`LC_MESSAGES`/`LANG`，其余回退英文） |
| `capture/` | 单一 CaptureSession、冻结帧、多显示器覆盖层、裁剪与动作；`window_probe.rs` 按堆叠顺序（扩展 `sort_windows_by_stacking` / X11 `_NET_CLIENT_LIST_STACKING`）下发速选候选。冻结帧像素由 `get_capture_frame` 以二进制 IPC 直传原始 RGBA（payload 只带几何），`StageTimings` 每次会话记一条分段耗时日志 |
| `recording/` | `RecordingLifecycle` 串起可信选区、平台帧源、有界背压、共享单调时钟、VP9/WebM writer、恢复分段、控制窗和结果库；`RecordingManager` 在同一 generation 槽拥有纯视频或 VP9 + Opus 双轨 session。内部音频固定为 48 kHz mono/stereo，Windows AV QA 已把 WGC 与 WASAPI 系统声/默认麦克风接线，macOS 13+ AV QA 已把 ScreenCaptureKit 系统声接线；模式由后端能力下发且默认无音频，macOS 麦克风、Linux 音源与正式发布仍未接入。`manifest.rs` 拥有原子 journal、长度/SHA-256 与删除/导出安全合同；缩略图读取器对 schema v2 严格核对 VP9/Opus 双轨元数据，只解码首个视频关键帧，异常双轨 remux 仍保持关闭；`media_protocol.rs` 在完整校验后签发结果窗专属租约，以最大 2 MiB 的单 Range 响应支持 WebM 库内播放，WebView 不接触真实路径。 |
| `capture/shell_extension.rs` | 自带 GNOME Shell 扩展的安装/卸载/状态、令牌校验与截图调用（逐屏原始 RGBA `CaptureArea`、逐屏 PNG `ScreenshotArea`、整屏 `Screenshot`，`include_str!` 内嵌 `gnome-extension/`）。**版本区分**：当前 Slint v2.0 实现位于 `crates/clippy-platform/src/gnome_extension.rs`，协议已升至 **v10**（`ShellHelperReady` 改为无参通知并配合 500ms claim 防抖，不再经 D-Bus 广播明文 token；含 `PrepareWindowPlacement`、`GetWindows` 与 `ShowCaptureBorder`/`HideCaptureBorder`）；本条目所指 legacy `apps/legacy-tauri/native/src/capture/shell_extension.rs` 冻结维护线停留在 **v7**。未知更高协议保持原文件和所有权；卸载只有得到运行实例的停用确认后才删文件，安装/卸载在 blocking worker 执行。GNOME Wayland 下没有面向普通应用的窗口几何接口，Portal 截图也要求“聚焦的应用”才能弹授权对话框，两件事仍由扩展兜底；安装与协议升级均需注销重登一次生效（`ReloadExtension` 已废弃，故有 `stale` 状态）。`place_window` 前置检查缓存在 `placement_token()` 里：成功长期有效、失败 30 秒重试、安装/卸载立即失效。详见 [docs/capture-linux.md](capture-linux.md) |
| `portal_shortcuts.rs` | 非 GNOME Wayland 的 XDG GlobalShortcuts Portal worker。完整配置一次性绑定到长生命周期 session；Portal 返回子集时逐动作记账。配置变化或录制快捷键会以代次取消正在等待用户确认的旧 Bind、关闭旧 session，再按完整配置建立新 session，避免旧会话与新会话同时响应。Tauri accelerator 会转换为 XDG `CTRL/ALT/SHIFT/LOGO + xkb keysym` 格式。 |
| `screenshot.rs` + `screenshot/*` | 原始截图帧契约、PNG 编解码与平台后端选择。Wayland 按 Mutter PipeWire → Shell 扩展逐屏 → Shell 整屏 → wlroots → Portal（非交互）→ GNOME → xcap 回退；临时文件由 `TemporaryScreenshotFile` 兜底删除。`desktop_scale_at` 是图片像素到 CSS 像素的唯一真实缩放查询。Linux 后端依据、限制和测量记录见 [capture-linux.md](capture-linux.md)，基准方法见 [bench-baseline.md](bench-baseline.md) |
| `pin/` | PinManager、内容来源、窗口尺寸、缩放/透明度/锁定和清理；`origins.rs` 的 `PinOriginRegistry`（挂在 `AppState.pin_origins`）记住"我们自己截下来复制走的图"原本在屏幕上的矩形，之后从历史里 Pin 同一张图时靠它贴回原处。键是**解码后像素**的 sha256（含宽高），不是 PNG 字节——图片经 arboard 走一圈是原始 RGBA，watcher 会重新编码，PNG 字节不稳定。登记方交出的是 `PinFingerprint`（已经算好的摘要 + 宽高），这样调用方能和剪贴板写入共用同一份解码像素，不必为登记再解一次或复制一份 16 MB；`lookup` 先只读 PNG 头比宽高，尺寸不匹配就直接返回，省掉整张解码。**内容尺寸的单位**：有原始矩形时直接用它（选区本来就是逻辑像素）；没有时入参是**图片像素**，`fit_content_size` 必须先按 `screenshot::desktop_scale_at` 查到的真实缩放折成 CSS 像素，拿 `scale_factor()` 或干脆不折算都会让贴图被放大再重采样。窗口外框另有 **252 px 高度下限**（竖排工具条要 249 px，随手框个小按钮的贴图按内容算只有一百来像素高，工具条会被切掉）——下限**只加高窗口、不改内容尺寸**，多出来的高度由前端留成左上角对齐的透明留白，否则"贴回原处"当场就偏。缩放时**只有位置真的可信才重新摆位**：Wayland 协议不把窗口位置告诉客户端，`outer_position()` 与 `Moved` 都是 GTK 自己那份假值，拿它算"保持中心"等于每格滚轮都把窗口传送到工作区原点（`known_pin_position` 因此在 Wayland 上返回 `None`） |
| `pin/commands.rs` / `lifecycle.rs` / `output.rs` / `project_file.rs` | `commands.rs` 只保留 Tauri wire adapter 与稳定 DTO re-export；窗口创建、状态迁移和清晰度任务由 `lifecycle.rs` 组合；`output.rs` 拥有画布 DTO、canonical/preview 选取、renderer v1/v2 路由及内部修订登记。Copy、普通保存和“保存可编辑版本”写出的 PNG 都只有当前扁平像素；可编辑状态由 SQLite 管理。`project_file.rs` 在建窗前完成扩展名、普通文件、160 MiB 上限和工程校验：旧 iTXt 工程可导入，本机扁平 PNG 只有像素哈希精确命中内部修订时才能恢复。领域函数不带 `#[tauri::command]`，可在没有注册 IPC 或创建窗口时直接测试 |
| `pin/project.rs` | 画布工程文档的信任边界，并保留自包含 iTXt v2/v3 的兼容读取。内部修订以 renderer v2、根图尺寸、累计 annotations/adjustments 恢复，画布从根图重放；旧容器仍校验原图 SHA-256 与 `preview.rgbaSha256`，损坏或未来版本安全降级为扁平 PNG。writer 与 reader 共用 64 MiB 合成图、64 MiB 原图、96 MiB 解压 JSON、160 MiB 容器预算。新保存不会把未打码原图嵌入输出 PNG；旧工程在下一次保存或复制时登记进内部修订链 |
| `pin/render_v2.rs` | Pin 工程与截图选区的权威最终合成器。Copy、扁平保存、可编辑保存和截图 Copy/Save/Pin 复用同一语义；调整、四种效果、九种矢量/文字工具全部走锁定版本的纯 Rust CPU 路径和内嵌 Noto 字体，不查询 WebView、GPU 或系统字体。相同输入以 RGBA SHA-256 金图锁定。渲染上限 32 Mi 像素、模糊缓存 32 Mi 像素、效果工作量 512 Mi 像素；任务在 blocking worker 执行。v1 未修改时复用 IDAT，第一次真实编辑才升级 v2 |
| `pin/resample.rs` | 为分数缩放桌面生成缓冲区分辨率的显示预览，并以 Lanczos3 初值和有界反投影补偿合成器缩小；任务后台全局串行、可取消、超预算回退原图。该预览只影响屏显，复制、保存和画布继续使用 canonical 原图。算法、内存预算和环境测量见 [pin-rendering.md](pin-rendering.md) |
| `pin/` 的 `update_pin` 应答 | 缩放/不透明度是**每帧**都会走的路，所以应答是 `PinState`（label、内容尺寸、scale、opacity、locked、position），**不带 `image_base64`/`text`**——每帧重编一张全图 base64 纯属浪费，而且会让前端重建图片 object URL、造成闪烁。前端 `react/pin/update-order.ts::mergePinState` 把它合并进手里那份 payload |
| `translation/` | provider、超时/重试、request-id、内容选择、Secret Service；启用的服务按 `spawn_blocking` 并行，单服务失败作为数据返回；`direction.rs` 在文本已是目标语言时按备选语言换向；`tts.rs` 走 dictvoice 取回音频 |
| `ocr.rs` / `ocr/`（legacy）与 `clippy-vision` / `apps/ocr-worker`（v2.0） | legacy `apps/legacy-tauri/` 保留 Tesseract 探测、子进程监控与协议；v2.0 主路径改为 `crates/clippy-vision` + `crates/clippy-ocr-protocol` + `apps/ocr-worker/`（ONNX Runtime CPU + 按需下载 PP-OCRv6 Small，无 Python/EdgeGNN 依赖）。测试不得以固定 `yield` 次数推测任务已经登记，必须观察 runtime 状态并带超时等待 |
| `storage.rs` + `storage/*` | SQLite/FTS5 初始化与搜索；列表 SQL 只物化 2048 Unicode 字符的正文摘要且不取 HTML/图片，当前焦点再走详情或图片命令；重复哈希的敏感标记只能升级不能降级。`image_revisions.rs` 管理不可变根图、累计编辑修订与 clip 映射；维护清理、统计、URL 缓存、翻译记录和测试各自隔离 |
| `dbus.rs` | **全部阻塞式 D-Bus 调用的唯一入口。** ashpd 打开了 zbus 的 `tokio` feature，于是 `zbus::blocking` 内部用一个静态多线程 runtime 做 `block_on`，在 tokio async worker 线程上调必然 panic（`Cannot start a runtime from within a runtime`）。这里先跳到一条干净的 OS 线程再开连接，调用方不必关心自己跑在什么线程上；别处不要直接用 `zbus::blocking`。**session 连接是复用的**：`Connection::session()` 每次都要重做 SASL 握手 + `Hello`（1~2 ms），而贴图缩放每一帧都要发一次 `PlaceWindow`，所以连接缓存在一个 `OnceLock<Mutex<Option<Connection>>>` 里。失效判据是 `worth_reconnecting`——`Error::MethodError` 说明对端应答了（连接是好的，绝不能重连重试），其余错误才丢缓存重连一次。**存入缓存的判据（`worth_caching`）必须是同一个的反面**：只按"调用成功"判会把一条被业务错误拒绝、但本身完好的连接扔掉，于是每次失败的探测都要重新握手一遍 |
| `image_io.rs` / `dialogs.rs` | PNG 与剪贴板互转；按配置的目录与文件名模板落盘（`SaveTarget`），同目录临时文件完整写入并 `sync_all` 后再原子、不覆盖地提交；`thumbnail_png` 给列表行缩图（`image` crate 的 `thumbnail()` 快路径，不是 Lanczos）；截图目录选择集中在 `dialogs.rs` 调用插件，可编辑 PNG 重开走原生拖放事件而不是文件对话框 |

录屏音频设备查询必须先在目录中预留caller绑定的查询身份，再异步枚举；完成时只发布当前、未发布且未过期的身份。
待发布与已发布快照共享目录上限；旧完成不能插入、刷新或复活已消费/淘汰的目录。前端丢弃旧响应不替代后端换发顺序保护。
默认无token选择不消费待发布目录，设备身份仍只在Rust中解析。见 `REC-AUDIO-CATALOG-ORDER-01` 规格。

双轨采集按三个独立阶段启动：各自线程内准备两个 factory、启动视频并完成首轮轮询握手、
首个有效视频帧已被 pipeline 接受后释放音频。首轮 None 允许 owner 返回准备中的会话；
暂停/恢复先检查有效首帧发布，不能给仍在等待释放的音频发同步控制。首轮有效帧保持立即
暂停合同。Windows WASAPI 准备阶段不 Start；worker 激活后返回 PCM 时间下界，平台和
混音封装必须转发。两个混音输入都有下界时从较早起点初始化 sample cursor，其它源的
默认激活返回 None，沿用原 constructor 行为。等待失败或取消由原线程回收 source，
预算、共享时钟与 epoch 裁切保持。见 `REC-FIRST-FRAME-AUDIO-01` 规格。

Windows WASAPI的包起点是原QPC对应的第一帧；包跨越启动/恢复下界时，只在已复制的
48kHz PCM上移除旧前缀，保留首个合法样本及之后完整块、原序号和原包末尾。原生缓冲仍按
完整帧数复制/释放，非整样本下界向上选择，QPC校准和公共暂停时钟保持。
见 `WIN-WASAPI-ACTIVATION-TAIL-01`；真实设备首包/声音与暂停恢复仍须单独验收。

双轨编码 owner 在 PCM 视频边界拆分时转交下一真实视频 head 下界，视频 EOS 后声明
没有后续真实帧。writer 按 PCM 块交替推进两轨，而不一次性补齐长空洞/停止尾段。
VP9 只提前编码已知视频下界之前确定的 CFR slot，保留下一 slot 图像与真实 native PTS；
同 slot 新帧仍可替换，占位图像不增加停止帧数或抢占分段边界。三十二包、一秒 PCM
和原视频预算保持。下一视频 head 缺失时的消费等待仍是独立边界；见 `REC-AV-GAP-DRAIN-01`。

双轨周期分段与编码线程 PCM 拆分共享原 CFR slot 边界；同 slot 后到帧等编码时间推进再
分段，原生 PTS 保持。局部纳秒时长的量化例外必须核对全局 CFR 起点及相邻 slot 终点。
VP9/Opus 交错器在实际 WebM 0.5 ms timecode 域内比较 packet 和未来 frontier，并以该
量化时间交给 mux，同时间视频在前；原单轨入队严格性、预算和 reader 顺序校验保持。
见 `REC-AV-CFR-SEGMENT-01`，只完成合成 codec/writer/worker 合同，实际设备与其它宿主未验。

## 前端模块

`js/settings/platform-capabilities.js` 只消费后端 typed `PlatformInfo`：设置页“关于”展示系统、会话、
桌面环境、架构、XWayland、Portal 接口版本，以及九项能力的状态和本地化 reason。它不读 user-agent、
不重复推断平台，所有后端文本通过文本节点写入 DOM。

主要文档窗口共用 `styles/window-shell.css` 的 Window Shell、Titlebar、标题副本和窗口控制按钮原语。
设置页由 `js/window-chrome.js` 绑定拖动、双击最大化和窗口按钮，原生动作仍从 `api.ts` facade
注入；`settings` 原生 capability 仅授予拖动、最小化与切换最大化所需权限，关闭仍走受保护的
`close_settings` 命令。Launcher、Viewer、录屏库与 Pin 工作区只复用 CSS 类名，并继续使用各自已有的
service adapter。动态贴图 capability 只匹配 `pin-image-*`、`pin-clip-*` 与 `pin-workspace-*`；固定
标签 `pin-workspaces` 使用独立的事件监听 capability，其拖动与关闭只能走按调用窗口校验的业务命令，
也不会进入贴图窗口的关闭确认、位置持久化或置顶生命周期。
截图覆盖层、长截图控制、Pin 画布与录屏控制浮层保留面向画面的高对比工具风格，不套用文档窗口壳层。

`styles/themes.css` 是六套主题 token 的唯一来源。录屏库与 Pin 工作区不得维护仅覆盖 light/dark 的
页面级配色分支；状态色和媒体表面通过语义 token 派生。窗口自己的 CSS 只负责尺寸、布局和业务状态，
不得重新定义标题栏基础交互样式。

### 页面入口与功能岛

| 入口 / 目录 | 运行形态 | 所有权 |
|---|---|---|
| `index.html` + `js/` | vanilla ES modules，局部挂载 `react/main/` | 剪贴板列表、预览、翻译与主窗口键盘状态 |
| `settings.html` + `js/settings/` | vanilla ES modules | 配置、快捷键、平台能力、OCR 与更新设置 |
| `capture-overlay.html` + `react/capture-overlay/` | React/TS 功能岛 | 冻结帧选区、标注、翻译与截图提交 |
| `longshot-controller.html` + `react/longshot-controller/` | React/TS 功能岛 | 长截图追加、预览、完成与取消控制 |
| `viewer.html` + `react/viewer/` | React/TS 功能岛 | 无限画布、OCR、扫码、取色、绘制与输出 |
| `pin.html` + `react/pin/` | React/TS 功能岛 | 贴图显示、缩放、编辑、保存与关闭协议 |
| `recording-control.html` + `react/recording-control/` | React/TS 功能岛 | 录屏暂停、继续、停止与取消 |
| `recordings.html` + `react/recording-library/` | React/TS 功能岛 | 完整结果、恢复分段、按需播放、导出、定位与删除 |
| `pin-workspaces.html` + `react/pin-workspace-library/` | React/TS 功能岛 | 已保存 Pin 的全局浏览、分组、重开与移除 |
| `launcher.html` + `react/action-launcher/` | React/TS 功能岛 | 类型化动作搜索、参数、运行与组合 |
| `react/annotation/` | 无独立入口的共享核心 | 截图、Pin 与查看器共用的操作文档和 Canvas 交互预览 |
| `react/shared/` | 无独立入口的共享核心 | i18n、工具栏放置与拖动行为 |

HTML 入口由 `vite.config.mjs` 显式登记。功能岛之间不直接导入页面级状态；共享内容必须下沉到
`annotation/`、`shared/` 或后端稳定协议。

| 模块 | 职责 |
|---|---|
| `js/clipboard-react-facade.js` | 主窗口对 React 列表的稳定 facade |
| `react/main/clipboardStore.ts` / `ClipboardWorkspace.tsx` / `ClipboardRow.tsx` | 唯一的列表状态、数据加载、虚拟化、IPC 动作与行/缩略图渲染实现 |
| `js/clipboard/` | React 列表复用的导航状态机与展示格式化 |
| `js/preview/classify.js` | **内容类型的唯一判定处**：有序规则表（guard 预筛 → detect → 渲染器），先匹配先赢 |
| `js/preview-panel.js` | 预览状态、异步判定尾段（Markdown/代码/富文本/纯文本）、延迟库与缓存 |
| `js/preview/*-renderers.js` | 代码、元数据、格式、加密、内容/OCR 渲染；badge 文案由命中的渲染器自己写 |
| `styles/themes.css` / `styles/window-shell.css` | 六主题语义 token，以及 Vanilla/React 共用的文档窗口壳层与标题栏基础样式 |
| `js/window-chrome.js` | Vanilla 自绘标题栏的 DOM 事件控制器；窗口动作由调用方注入，不直接访问 Tauri |
| `react/main/translationStore.ts` | 主预览翻译状态、多服务结果卡、单服务重试与陈旧响应保护 |
| `styles/components.css::.translation-host` | React 翻译面板的挂载壳：`.preview-panel` 的 flex 子项必须自己有 `min-height: 0` 与 `max-height`，否则 `.translation-panel` 的百分比 `max-height` 相对 auto 高度失效，翻译区会把预览内容挤没、自己被窗口裁掉。主窗口高度对所有面板组合恒定（`MAIN_WINDOW_HEIGHT`），翻译区靠这个上限和自身滚动落位——高度随预览变化会连带改变列表可见行数，列表跟着重排比翻译区挤一点更难用 |
| `js/translation-providers.ts` | 服务显示名、默认端点与能力标记（设置页/主面板/选区翻译共用） |
| `react/capture-overlay/` | 冻结画面上的全部截图交互：窗口速选、选区移动/缩放、贴着选区的完整工具条、标注、提交与选区翻译（只有这一个窗口） |
| `react/annotation/` | 与窗口无关的 legacy 标注核心：16 个工具（选择/绘制/效果三组，对应下文工具表）、图像调整、撤销/重做和 Canvas 交互预览（Slint v2.0 `UnifiedAnnotationBar` 为 17 项可见界面工具 + 历史 `Step` 渲染兼容，见文档顶部迁移边界）。Pin 与截图覆盖层都只提交 v2 操作文档，最终 Copy/Save/Pin 由后端合成，Canvas 不再决定产物像素 |
| `js/settings/` | 主题、自动粘贴授权、快捷键录制与注册失败提示、OCR、统计、分页（`tabs.js`）与窗口速选服务卡片（`window-probe.js`）控制器 |
| `react/pin/` | 首帧就绪、工具栏、拖动阈值和 rAF 更新合并。画布文档的唯一坐标系是 canonical source pixels；补偿 preview 不进入交互/renderer。`projectSchema.ts` 在 IPC 后再次防御性校验持久化文档，`usePinCanvas.ts` 恢复 annotations/adjustments/history baseline 并用 revision/savedRevision 判断 dirty；新建/编辑后文档提交 renderer v2 操作层，不上传一份互相竞争的 WebView PNG。关闭工具只停交互，已有 composition 仍覆盖显示。editable save、flat export 与最新合成复制是三个显式动作，但共用后端权威合成结果。手势仍由 `gestures.ts` 的纯规则与 `App.tsx` 的非被动原生监听器执行；`update_pin` 同一时刻只许一个请求在飞、在飞就攒着，避免每帧向 GTK 主线程堆同步 IPC |
| `react/pin/rendering.ts` | 只保留 `isPixelExact` 与 `isBufferExact` 两条屏显滤镜判据；真实缩放和缓冲区缩放由后端随 payload 下发，不能用 `scale == 1` 或 `devicePixelRatio` 猜测。完整原因和验证数据见 [pin-rendering.md](pin-rendering.md) |

## 内容类型只有一套标准

类型判定的**唯一**入口是 `js/preview/classify.js` 的有序规则表，结果只显示在预览面板的
`#preview-type-badge` 上。**列表行不显示类型**：后端 `content_type` 只有 text/html/image
三档（按剪贴板 flavor 定），而预览是按内容嗅探（YAML/JWT/TIMESTAMP…），两边同时显示必然
自相矛盾——同一条 HTML 片段会一边被标成 HTML、一边被标成 YAML。因此 `clipboard/formatters.js`
故意不提供类型格式化函数，列表行的 meta 只剩"大小 · 时间"。

表里 `guard` 只做廉价的长度/前缀预筛，`detect` 才承担语义，返回值原样透传给渲染器（哈希类型、
编码结果不重算）。顺序本身就是语义：JWT 必须早于可逆编码，否则三段 Base64 会被当成普通 Base64。
badge 文案跟着渲染器走而不是写在表里——文案和渲染方式本来就是一回事，分开写必然再次分叉。
表判不出来的留给 `preview-panel.js` 的异步尾段：Markdown、`hljs.highlightAuto`（relevance > 5
且排除 `xml`）、`html_content` 富文本、纯文本。列表只持有正文摘要；HTML 或摘要字节数小于
`byte_size` 的非图片焦点通过 `get_clip_detail` 的 blocking worker 拉完整正文，小文本直接复用已完整的
列表负载，不能拿 2048 字符摘要冒充完整结构，也不应为每条小文本增加一次 IPC。

哈希与可逆编码的边界靠"解码结果是否是合法 UTF-8"划，不靠顺序也不靠长度
（`detectors.js::decodeReadableBytes`）。纯 hex 的摘要同时也是合法 Base64 字符集，而
`atob`/hex 解出来的是"一字节一字符"的 Latin-1 串——按 Latin-1 判可读性时 0xA0-0xFF 全算
正常字符，随机字节里通常有七八成落在这个区间，比例阈值拦不住，MD5 于是被标成 BASE64 并显示成乱码。
反过来把 `hash` 提到 `encoding` 前面，或者像以前那样在 hex 分支里按长度黑名单排除
32/40/64/128，又会把正好 16/20/32/64 字节的 hex 编码文本误判成摘要。真正编码过的文本几乎
一定是合法 UTF-8，摘要的随机字节几乎一定不是，因此严格 UTF-8 解码同时解决两个方向；
顺带修掉了 UTF-8 内容被按 Latin-1 显示成乱码的老问题（图片魔数仍按原始字节判）。

## 主窗口键盘状态机

键盘归属按**焦点位置**单点解析（`js/keyboard-router.js::resolveKeyboardMode`），先匹配先赢：
`codec > search > translation > list`。不按"面板是否可见"判定，因为键盘操作下焦点不会自己跑出侧栏，
"只有 `` ` `` 能切回列表"才成立；而鼠标点回中间列表能立刻把键盘交还列表。

| 模式 | 谁拥有键盘 | 被路由拦下的键 | 其余按键 |
|---|---|---|---|
| `codec` | 焦点在 `#codec-panel` 内（`` ` `` 打开左侧栏） | `` ` ``、`Esc` 关面板并把焦点还给列表 | 全部交给面板自己（字母/数字打进输入框，不驱动列表） |
| `codec` 内层 | 自定义下拉展开中 | `Esc` 只收起下拉并 `stopPropagation()`，不外泄给上表 | 收起后再按一次 `Esc` 才关侧栏 |
| `search` | 搜索框聚焦 | `Esc` 逐级退出（清空 → 收起 → 隐藏窗口） | 交给 input，`` ` `` 能正常打出反引号 |
| `translation` | 焦点在 `#translation-react-root` 内（`Shift+Tab` 显式送入） | `Ctrl+Enter` 翻译；`Esc`/`Tab` 只把焦点交回列表（预览留着）；`` ` `` 切侧栏 | 放行原生滚动与按钮语义 |
| `list` | 默认（预览开着也一样） | `w/a/s/d`、方向键、`1-9/0`、`Enter`、`Space`、`Ctrl+P`、`Ctrl+Enter`、`Tab`/`Esc` | 带修饰键的其它组合一律放行 |

Slint v2.0 在 [history.slint](../apps/slint/ui/history.slint)、[codec.slint](../apps/slint/ui/codec.slint)、[history-preview.slint](../apps/slint/ui/history-preview.slint) 与 [app-window.slint](../apps/slint/ui/app-window.slint) 中采用同一“搜索输入框/独立编解码窗口优先让渡”原则：`search.has-focus` 时放行字母/数字/空格输入并用 `Down` 回到列表第 0 行；列表聚焦时路由 `w`/`s`/`a`/`d`、方向键（第 0 行或空列表 `Up`/`W` 唤起搜索，左右按 `All` 右侧 / `Favorites` 左侧镜像展开三图标非挤压渐变浮层并步进操作按钮，或切换标签；同时支持鼠标右键与 `⋯` 触发器切换该浮层）、`1-9`/`0`、`Enter`/`Space`（优先执行聚焦中的行内图标动作）、`Ctrl+C`、`Ctrl+P`、`Ctrl+Enter`（触发预览翻译；在独立 `CodecWindow` 内则优先由源输入框快捷键重运行编解码）、`Ctrl+F`、`Ctrl+K`、`Ctrl+O`、`` ` ``（切换 `920×600` 独立 `CodecWindow` 并通过 [codec_pane.rs](../apps/slint/src/app/codec_pane.rs) 自动预载非敏感纯文本条目，默认 `Encode Base64` 并在智能识别时自动切换，支持 `Open in Actions` 转入 `ToolsWindow`）、`Shift+Tab`/`Tab` 预览与列表焦点往返以及三段 `Esc`（清空搜索 → 隐藏搜索 → 收起行内动作 → 关闭预览侧栏 → 隐藏面板）。刷新/删除条目时由 [app.rs](../apps/slint/src/app.rs) `compute_next_selection` 保持原 ID 或钳位至后继行，并通过 [service.rs](../crates/clippy-storage/src/service.rs) 进行无 `200` 条上限限制的 `50` 条真偏移分页、精确 `All`/`Favorites` 计数、无底栏无打断滚动/`End` 触底续载；右侧预览栏与旧版 `.preview-panel` 保持一致不设底部按钮栏（仅保留 `36 px` 实心强调色顶栏、无边框可选纯文本 `plain_styled`、可点击打开图片查看器的画布与 OCR 卡及贴底翻译栏）、格式徽章与可关闭状态条；21 项本地编解码均由 `clippy_core::codec` 纯 Rust 执行。

方向键与 `ws` 在 `list` 模式下**始终**驱动列表：Tab 打开预览不再把焦点塞进翻译面板，
焦点要进翻译区必须显式 `Shift+Tab`。焦点撤离翻译面板时先 `blur()` 再 focus `#list-panel`，
不留"谁也不拥有"的中间态。

**焦点归属跟着条目走，不跟着索引走。** `focusedRow` 只有两种含义：`-1` 是"没有焦点行"，
`0..N-1` 指向 `visibleItems()` 里那一条。所以列表内容被释放（面板关闭、`releaseMemory`）时
必须报 `-1` 而不是 `0`——空列表上的 0 是个不存在的行；而 `prependClip` 收到新条目时按**id**
找回原来那一行，不做 `focusedRow ± 1`。两条规则缺一个的后果都是同一个用户可见症状：
面板关着时到达的新条目把焦点挤到第二行，而 Pin 的两个入口（全局快捷键、`Ctrl+P`）都读
`getFocusedClip()`、列表行上又没有 Pin 按钮，于是"截图复制完去 Pin，贴出来的是上一张图"。
`prependClip` 只在 `react/main/clipboardStore.ts` 实现；不要恢复一份不接产品入口的镜像状态机，
否则行为修复会再次分叉。

**但"跟着条目走"只对握着焦点的面板成立。** 全局快捷键不会抢焦点，所以它触发时
`document.hasFocus()` 为假就说明"焦点行"是上一轮会话留下的残影，不是用户正看着的行——
`pin-target.js::resolvePinTarget` 因此把面板是否有焦点作为第三个参数，为假时一律问后端要
最新一条。这一步不能省：侧栏（预览/编解码）开着时失焦**不隐藏**主窗口
（`window_events.rs::should_hide_on_focus_loss` 与 `app.js::onWindowBlur`），
于是 `releaseMemory()` 不会跑、列表连焦点一起活过整个截图流程，`prependClip` 按 id
把焦点跟着老条目挪到第 1 行，按 Pin 贴出来的就是上一张。
同理 `onWindowFocus` 的**两条分支**都要 `restoreRender()`——重新聚焦算一轮新会话，
而 `refresh()` 里的 `normalizeAfterRefresh` 只做钳位、不复位。

**列表行只取缩略图。** 库里存的是原图，行里那格是 48 CSS px，所以唯一的 React 列表渲染器走
`get_clip_thumbnail`（后端缩到最长边 128 px 并按 id 缓存），只有预览面板取
`get_clip_image` 原图。退回原图后功能照样对，只是每开一次面板就把十几 MB 送进 webview
并做十几次全尺寸 PNG 解码，全落在 webview 那一个线程上。

"内层先吃掉、吃掉就不外泄"是这套状态机的通用规则：嵌套控件消费了某个键就必须
`stopPropagation()`，否则一次 `Esc` 会同时收下拉 + 关侧栏，输入框里的内容跟着一起没了。
反过来，路由拦下一个键之前也要确认动作真的发生了（`Shift+Tab` 只在焦点确实进了翻译面板时才
`preventDefault`；翻译进行中按钮 disabled、无选中条目时面板 render 成 null，这时把键还给浏览器）。

codec 侧栏的操作可以显式收藏（`codec-favorites` 分组，localStorage `clippy-codec-favorites`），
星星按钮用 `js/icons.js` 的描边/实心两个图标切换状态，与列表行的收藏按钮同一套图标。
收藏是跨版本的外部输入：`init()` 会剔掉下拉里已不存在的操作并回写自愈，且不把值拼进 CSS
选择器（带引号的脏值会让 `querySelector` 抛错，`codec.init()` 中断则整个主窗口初始化不完）。
面板里的操作名、分组标题、按钮提示和输入框占位符全部挂 `data-i18n`（专有名词如 Base64/JWT/SHA 不翻译），
下拉触发按钮的文案与收藏分组是 JS 写入的，`applyToDOM` 碰不到，因此语言切换后由 `codec.refreshLabels()` 补齐。

一次操作产出多个不同种类的值时（时间戳的 Local/UTC/ISO、进制的四种写法、URL 各段、JWT 的
Header/Payload），`_runOp` 返回 `{ fields: [{ label, value, group? }] }` 而不是拼好的多行文本，
输出区渲染成一行一对按钮：点键只复制键，点值只复制值，整段复制仍走工具条上的 📋。
所以 `#codec-output` 是 `<div>` 而不是 `<pre>`（`<pre>` 只容纳短语内容，装不了按钮行），
单值结果靠 CSS 的 `white-space: pre-wrap` 保持原样。"复制全部"和 ⇅ 读模块内的 `_outputText`
而不是 `textContent`——多字段 DOM 里键值之间没有分隔符，拼出来的文本不可用。
字段键名是文案，换语言后由 `refreshLabels()` 重算一遍（JWT 的 Header/Payload、UTC/ISO 8601
等规范里的专有字段名不翻译）。

失焦自动隐藏与这套状态机配套：legacy 在 `app/window_events.rs::should_hide_on_focus_loss(preview, codec)` 中豁免预览与编解码侧栏；Slint v2.0 在 [app.rs](../apps/slint/src/app.rs) `should_auto_hide_on_blur` 与 `handle_window_focus` 中沿用 `200 ms` 失焦防抖，仅在无设置页、独立 `CodecWindow`、预览侧栏、工具箱、启动器、文件对话框、阻塞操作、截屏流程与聚焦的自有 Pin/工作区/编辑器窗口时自动隐藏（非聚焦桌面的 Pin 贴图不阻断主面板失焦隐藏）。主窗口里也不允许出现原生 `<select>`——
WebKitGTK 的原生下拉是独立 GTK 弹窗，一打开 webview 就失焦，看着像窗口崩掉；
所有下拉都用 `js/custom-select.js`（支持分组标题与动态选项 `refresh()`），
`entrypoints-smoke.test.js` 锁定 `index.html` 里 `<select>` 数量为 0。

## 标注工具

分组即覆盖层工具条上排的分组（`capture-overlay/tools.tsx::TOOL_GROUPS`，成员由
`annotation-tools.test.js` 锁定；工具 id 与标注核心的 `TOOL_DRAFTS ∪ MANUAL_TOOLS` 对齐，
差别只有 `crop → select`）。

| 分组 | 工具 | 说明 |
|---|---|---|
| 选择 | select、object、eraser | select 就是框选/移动/缩放选区（选区自己是裁剪框，因此没有独立的 crop 工具）；选中/拖动已有标注；橡皮一次点击删一个标注（保持撤销粒度） |
| 绘制 | pen、marker、rect、ellipse、line、arrow、measure、text | 四种拖拽形态（折线/矩形/线段/文本）复用同一套包围盒、命中与移动逻辑；marker 半透明且笔宽更粗，ellipse 只在轮廓附近命中，measure 标注原图像素长度 |
| 效果 | highlight、blur、mosaic、spotlight、magnifier | blur/mosaic/spotlight/magnifier 需要读取或压暗底图，因此始终先于矢量标注绘制，magnifier 从原图重采样使预览与导出清晰度一致；highlight 只是半透明矢量色块，按用途归在这一组，绘制顺序仍跟随矢量标注 |

画质验收分为两层：`annotation-tools.test.js` 验证 select/object/eraser 和 13 种像素工具在
普通、边界、缩放坐标下的交互语义；`canvas-export-smoke.ts` 在真实 Firefox Canvas 中把 13 种
像素工具逐个跑过普通位置、图像边缘及 1×/2× DPR。Rust `render_v2` 继续作为 Copy/Save/Pin
的权威输出，以 RGBA 金图、选区/整图逐像素等价和透明边缘测试约束。模糊、马赛克与双线性
放大采样都必须在预乘 alpha 空间运算，完全透明像素中不可见的 RGB 不得污染可见边缘。

选中框和对象移动使用实际绘制外接框：线宽、marker 笔宽、箭头、测量刻度/文字和 CJK 文本均
计入边界，避免对象坐标仍在图内但可见像素已被裁掉。Canvas 预览与 Rust 输出都固定为 500
字重；预览仍使用宿主 UI 字体，最终文件固定使用仓库内 Noto Sans CJK SC，因此仅允许字体
光栅化造成的小范围像素差异。

## 详细核心流程

```text
clipboard item -> preview -> translate/copy

shortcut -> frozen monitor frames -> overlay window (hidden) -> geometry payload + raw RGBA frame
         -> click empty space = whole screen / click a window = that window / drag = free area
         -> toolbar beside the selection: annotate, adjust, still re-frame
         -> check mark -> selection + renderer v2 document -> backend frozen-frame render -> copy/save/pin
         -> translate -> backend crop -> local OCR -> text translation

clip/image/capture -> PinManager -> hidden window -> first frame ready
                   -> show + focus + PlaceWindow(original rect, above) or Tauri fallback
                   -> scale/opacity/lock/copy/save -> destroy cleanup
```

贴图窗口落在**原始矩形**上而不是屏幕中间：截图选区的桌面逻辑坐标随 `commit_capture_action`
一路传到 `PinOrigin`，窗口位置是 `origin − SHADOW_GUTTER`（内容区相对窗口原点偏移 12 像素），
尺寸按 `origin_content_size` 只缩不放地钳进工作区。没有来源信息的图（从别处复制来的）
仍居中，这是设计而不是退化。GNOME Wayland 上 `set_position` 与 `set_always_on_top` 都是静默
空操作，摆位和置顶只能借道 Shell 扩展的 `PlaceWindow`（协议 v3 起提供），因此顺序必须是
`show()` → `set_focus()` → `PlaceWindow`（`MetaWindow` 要窗口映射后才存在），缩放之后还要再摆一次
（改尺寸会把窗口带回普通层）；尺寸始终留在客户端。两条路都失败只是位置/层级不理想，
**绝不让贴图本身失败**。细节见 [capture-linux.md](capture-linux.md) §1、§4。

截图只有覆盖层一个窗口，不再有独立的编辑器窗口。三态由选区推导，不额外存状态：
没有选区是 idle（悬停高亮可速选），按住不放是 dragging（框选/移动/缩放选区，或画一笔标注），
有选区是 editing（工具条贴在选区旁，选区仍可拖动与缩放）。点对钩时前端只把
逻辑选区与 renderer v2 操作层交给 `commit_capture_action`。后端核对 session/monitor/物理尺寸，
从可信冻结帧渲染完整画面，再通过同一 SVG viewBox 只输出选区；所以跨选区的路径与模糊邻域
不会丢失，WebView 也不再上传另一份最终 PNG。合成在 blocking worker 执行；渲染期间取消会让
后续 session 认领失败，不会产生剪贴板/文件/窗口副作用。选区翻译仍直接后端裁原始像素给本地 OCR。

铺满全屏的选区没有"移动"余量，所以 `geometry.ts::coversBounds` 让它内部的拖拽回到重新框选
（否则点一下取了整屏之后就再也框不出小区域）；缩放手柄不受当前工具影响，标注工具激活时仍可改框。
工具条落点由 `toolbarPlacement` 计算：优先贴选区下方，放不下翻到上方，都放不下压在视口底部。
窗口速选依赖 `xcap::Window::all()`（本质是 X11/xcb 枚举），枚举失败或返回空时后端记 `log::info`、
覆盖层显示 "Window picking unavailable in this session"，让 Wayland 下的退化可见。
覆盖层窗口本身必须由合成器摆放，坐标与窗口几何的换算细节见 [capture-linux.md](capture-linux.md)。
底图不走 JSON：`get_capture_frame` 用二进制 IPC 直传原始 RGBA，前端 `putImageData` 铺进离屏 canvas
（`react/annotation/frameImage.ts`），因此标注渲染层的底图类型是
`FrameImage = HTMLImageElement | HTMLCanvasElement`。像素改回 PNG + base64 会让覆盖层出现的时间翻倍。

## 自动粘贴状态

```text
X11     : capture _NET_ACTIVE_WINDOW -> hide Clippy -> restore/confirm -> Ctrl+V
Wayland : select keyboard + persist_mode=2 -> rolling restore token -> reused session
Fallback: permission/backend/injection failure -> clipboard remains populated, no key injection
```

快捷键注册失败（Wayland Portal 不可用/被拒绝、GNOME 写入失败、X11 组合被占用）由后端记账，`get_shortcut_failures` 可随时读取，因此启动阶段早于设置页监听的失败也能显示；设置页对同一动作只保留最新一条，保存成功后重新拉取。注册、保存后更新和录制结束的恢复三条路径都记账，且都按动作归因：X11 逐个 `register`（不用全有或全无的 `register_multiple`），GNOME 恢复逐个写 binding 后只重启一次 gsd，Portal 则核对 Bind 返回的真实子集，因此一个键位失败不会连坐另外两个。Clippy 内部三个快捷键互相冲突由前端判定（它能读到未保存的录制值），GNOME 桌面级冲突由 Rust 枚举，X11 与 Portal 无法通用枚举其它应用时明确报告"无法检查"而不是"无冲突"。

GNOME 自定义快捷键条目路径按 command 认领而不是写死 `custom0/1/2`：这些编号先到先得，用户自己建的快捷键很可能已经占用，直接覆盖 name/command/binding 会静默销毁它。启动时读一次 `custom-keybindings`，认出带 Clippy D-Bus 方法的条目就原地复用，认不出来的再取未占用编号，结果在进程内缓存（`gsettings_shortcuts::plan_slots`）。

设置窗口关闭时，快捷键录制控制器先等待 `resume_shortcuts` 完成再关闭；Rust `AppState` 以原子标志和转换锁提供窗口销毁后的幂等恢复兜底。Portal 录制暂停还会等待 session 真正关闭；若 Bind 正停在系统确认界面，代次 watch 会先取消请求并清理 session，再确认暂停完成。

`XDG_SESSION_TYPE` 优先于残留的 display 环境变量；只有已判定为 Wayland 且同时存在 `DISPLAY` 才报告 XWayland。Portal 服务存在不等于所有接口都存在，能力探测按接口读取 `version`，缺失时不再误报成“等待授权”。Portal token 不进入普通配置；Unix 独立文件必须为 0600、目录为 0700，Windows 文件和目录使用禁止继承宽松权限的受保护 DACL，只保留当前用户的完整访问 ACE。配置与 restore token 都通过同一私有文件替换函数提交：Unix 使用 `rename`，Windows 使用 `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`，替换后再次校正最终路径权限。首次 Portal 确认、撤权和桌面后端是否允许静默恢复仍属于真实桌面人工验收。
截图 Portal 的交互模式由截图用户动作显式开启；后台或未来自动任务应传入非交互模式，避免隐式弹出桌面授权。

OCR 仍通过 CLI 子进程隔离 Tesseract ABI。仅在 debug 构建或 QA 身份（`set_allow_dev_env_overrides(true)`）下允许读取 `CLIPPY_OCR_MANIFEST`、`CLIPPY_TESSERACT_PATH` 与 `CLIPPY_TRANSLATE_WORKER_PATH` 等外部覆盖环境变量，正式 Release 默认禁用；Tesseract 解析顺序为（允许时）显式环境变量、应用同目录/
macOS Resources 中的未来 sidecar、进程 PATH、平台常见安装目录；每个候选必须通过 `--version` 才会
用于识别，因此能力探测与真正执行不会指向两份不同程序。探测成功和失败都做进程内缓存；Linux
应用内安装成功或已缓存路径启动时报 `NotFound` 时立即失效。OCR 持久缓存优先，同一 clip 的在途请求
合并为一次子进程，全局只运行一个 Tesseract，避免快速切换图片时与主窗口/截图争抢 CPU 和内存。
进程监督返回有界原始 stdout，由 Tesseract 和增强协议各自解析；任何超时、输出超限或管道错误都先
`kill` 并 `wait` 回收子进程，再释放全局许可。查看器的 `StructuredOcr` 仍由 `protocol.rs` 单点定义，
领域拆分不得改变 serde 字段、fallback reason 或缓存 identity。
当前发布包不含 Tesseract，Linux 才提供用户点击触发的 apt 安装；Windows/macOS 设置页展示各自安装
方式，不能调用 Linux 提权命令。

## 安全规则

- 敏感条目在 Rust 内容选择阶段拒绝翻译；朗读条目文本走同一条内容选择路径，因此同样被拒绝。
- 朗读音频由 Rust 取回后以 data URL 播放，webview 不直接请求 dictvoice；文本长度上限 200 字符。
- 图片翻译只把本地 OCR 文本发送给 provider，不上传原图。
- API key 只进入系统 Secret Service，不提供明文 fallback。
- 配置、数据库、Portal restore token 等本地私有文件在 Unix 校正为 0600/0700，在 Windows 校正为
  仅当前用户可访问的受保护 DACL；临时文件替换后必须重新验证最终路径权限。
- 成功的译文与原文落在同一个 SQLite 库（`translation_history`，全库上限 500 条）：条目删除、历史清空和上限清理都会一并删除它的译文，设置里另有"清空已保存的译文"入口。敏感条目从不进入翻译，因此也不会产生记录。
- 上面这条"删条目必然删译文"以及 `clips` 与 `clips_fts` 的一致性由事务保证：`insert_clip`、`delete_clip`、`clear_history`、`delete_entries` 都用 `unchecked_transaction()` 包住多条语句（`StorageEngine` 只持有 `&self`，并发已由外层 `Arc<Mutex<_>>` 串行化）。没有事务时中途失败会留下"搜得到但已不存在"的 FTS 幽灵行或删不掉的译文，而 `rebuild_fts_once` 只在 schema 版本变化时跑，索引不会自己长回来。
- 截图保存目录与文件名模板可配置（留空即内置默认 `~/Pictures/Clippy`）：模板只生成文件名，路径分隔符与前导点被清洗，写不到目录之外；同名时追加序号，不覆盖已有文件。
- 用户纯文本必须使用 React 文本节点或 `textContent`。只有
  `scripts/check-html-sinks.mjs` 登记的富文本 sink 可以写 `innerHTML`，且输入必须先经过该脚本
  认可的 DOMPurify 严格配置；增加 sink 必须同时更新 allowlist 和安全回归。
- URL 元数据仅访问最多 8 KiB、无凭据的 HTTP(S)，关闭环境代理和重定向；自定义 ureq resolver 把实际交给连接器的整组地址逐个按私有/保留策略校验，解析失败或混合公网/私网均 fail closed。请求总并发为 2、超时 5 秒、HTML 上限 1 MiB，标题/描述/站点名分别限制为 512/2048/256 Unicode 字符。favicon 使用页面 URL 的 `Url::join` 解析后走同一 resolver，只接受最多 64 KiB 的 PNG/JPEG/GIF/WebP/ICO，转成 data URL 后交给 WebView；前端同时限制 data URL 长度，并拒绝历史缓存中的外链或 SVG favicon。
- tmux 捕获只管理六个 copy-mode 按键：首次启用前把原始 `list-keys` 指令写入当前用户 0600 备份，后续重建不覆盖备份，禁用以 `source-file` 恢复。新实现不创建全局 hook；仅精确识别并清理旧版 Clippy 自己留下的 hook。每条 tmux 命令都检查退出状态，管道路径使用 POSIX 单引号转义。
- 剪贴板敏感检测覆盖嵌入式服务 token、Bearer/赋值/JSON 形式、AWS secret 与私钥头；相同哈希再次出现时，`is_sensitive` 只能从普通升级为敏感，不能降级。
- 翻译响应有超时与 1 MiB 上限；数学表达式不使用 `eval`/`Function`。
- 非 2xx 响应只在 4xx 时读取最多 4 KiB 正文用于错误归类（把"缺少/无效 key"从不透明的 `http_status` 里区分出来），5xx 正文一律不读，网关错误页不会被误判成凭据问题。

## 质量门禁

| 证据 | 入口 | 能证明什么 | 不能替代什么 |
|---|---|---|---|
| 本地完整门禁 | `./scripts/ci-local.sh` | 当前宿主的 core/platform/storage/Slint v2.0 路径（含 X11 回归、UI/发布契约与 workers 测试） | legacy 维护兼容、非宿主条件编译、原生桌面行为 |
| 可选交叉检查 | `CLIPPY_CROSS_CHECK=1 ./scripts/ci-local.sh` | 已安装目标和工具链可覆盖的编译期问题 | 目标系统测试、平台 API、桌面权限 |
| 同 SHA 原生 CI | `.github/workflows/build.yml` + `verify-native-ci.mjs` | Ubuntu、Windows、macOS 原生 check/clippy/test | 安装包签名、真实桌面交互 |
| Native/人工 QA | `native-qa.yml` + [native-qa.md](native-qa.md) | 安装包、权限、焦点、混合 DPI、Wayland/macOS/Windows 交互 | 自动单元测试与代码合同门禁 |

四种证据独立记录，不能互相替代；跳过项不计为通过。`./scripts/ci-local.sh` 默认执行 `current`：
core/platform/storage 与 Slint 的 fmt/check/clippy/test、`check-gnome-extension.sh`、Node 契约/Vitest/`workers/cf-translate` 测试与 X11 回归，不编译 Tauri/WebView。旧版维护使用
`--segment legacy`，需要同时验证两套时显式使用 `--segment all`；这两种模式会重新生成 legacy 的
Cargo、Node 和前端产物。AppImage 可视 smoke 与历史 DOM/像素门禁只属于 legacy 维护证据。

Slint QA 的包入口为 `apps/slint/Packager.qa.toml`。workflow 先显式构建 `clippy-slint-qa`，Packager
配置只描述包内容，不用跨平台 shell hook 隐式编译；产物使用独立二进制和桌面入口，
使用 `com.clippy.qa.slint` 安装身份并携带 MIT 与 Slint 第三方许可；这只证明打包边界。数据目录、
单实例与快捷键服务在接入 `clippy-platform` 适配器后仍需逐项验证，不能因安装包 ID 已隔离就计作
运行期隔离完成。Native QA 保留独立的 `qa-legacy-*` 和 `qa-slint-*` job；两者只共用
`scripts/qa-build-info.mjs` 元数据合同，不共用打包命令或功能开关。该脚本从当前 manifest、lockfile
和 Packager 配置读取实际版本与身份，扩展字段不能覆盖 backend/framework/renderer/SHA 等保留值。
