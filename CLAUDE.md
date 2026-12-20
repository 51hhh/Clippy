# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目简介

Clippy 是跨平台轻量剪贴板管理器。自 **v2.0.0** 起主产品已正式采用 **Slint 1.19.0 + Rust** 原生架构（[apps/slint/](apps/slint/)，脱离 WebView/Tauri/GTK 运行时），兼容并自动备份 `v0.1.21` SQLite 数据库与设置；`apps/legacy-tauri/` 作为 `v0.1.x`（Tauri 2.12.4 + WebView）冻结维护线保留。
当前架构见 `docs/architecture.md`，历史设计见
`docs/superpowers/specs/2026-04-24-clippy-clipboard-manager-design.md`。

已交付核心能力：
- **主面板、预览与工具窗口**：380×500 浮动列表（SQLite `OFFSET` 真分页与异步缩略图）、Tab 展开富预览侧栏（纯文本选取、安全 HTML/表格渲染、21 语言语法高亮）、`Ctrl/Cmd+K` 动作启动器、`CodecWindow` 21 项本地编解码、Markdown/翻译工作台与内存解码原生 MP3 朗读；
- **截图、长截图与录屏**：多显示器冻结截图（X11/GNOME Wayland/Windows WGC/macOS ScreenCaptureKit）、窗口悬停速选与纯像素组件子区域吸附（`Tab` 层级切换）、窗口四角 2D L 型弧拟合圆角探测（`R0..R32` + `decontaminate_window_corners` 去色边）、融合样式/水印浮窗、本地 OCR 一键敏感信息打码 (`Smart redact`)、识别浮窗（`OCR` / `QR` / `LaTeX`）、桌面穿透全向手动长截图（`LS-PASSTHROUGH-01`）、VP9 + Opus 双声源区域录屏与正式包默认开放的录屏库内原生回放（Linux PulseAudio / Windows WASAPI / macOS CoreAudio）；
- **贴图与三端统一标注**：净图区 1:1 像素对齐无常驻右竖条、`PinOriginRegistry` 原位原大小弹出与 GNOME Shell 扩展 v9 映射前就位、悬停 `#1c1d22f0` 顶缘微条与可滚动 `⋯`/右键菜单、`10%` 至桌面工作区上限纯等比缩放（`>= 400%` 像素锐化，持久化 `0.25..=4.0`）、`Ctrl/Cmd+滚轮` 无黑底真透明调光、置顶与 `ScaleFactorChanged` 表面重同步；贴图拆离式无边框 `PinEditBarWindow` / `PinAdjustmentsWindow`（零缩放/零位移，非 GNOME Wayland 保留窗内 `84px` / `edit-dock-overlay` 兜底）与独立查看/编辑器共用 17 项界面工具 `UnifiedAnnotationBar`（保留后端 `Annotation::Step` 历史修订渲染兼容、连续粗细滑条、原位点击文字 + 胶囊底色）及轻量 `CanvasAdjustmentsPopover`；
- **按需离线 OCR、表格与公式转 LaTeX**：安装包采用 `runtime-only` 分发，随包内置 `apps/ocr-worker/`（PP-OCRv6 Small 检测/识别与 PP-LCNet 方向模型）与 `apps/translate-worker/`（`ct2rs` 加载 Argos `en ↔ zh`）；`ImageTextWindow` 支持 3+ 列表格重构、空白格检墨补识与 `Text / Table / Translation` 三分页及 `Copy Markdown / TSV` 导出；`FormulaWindow` 支持多模态 Vision LLM（含 CF 网关 `image_url` 透传、深底反色预处理与模型切换）及纯 Rust `resvg` AST→SVG 离线预览与 `Raw / $...$ / $$...$$ / \[...\]` 导出；同时支持 OpenAI-compatible 与自部署 [Cloudflare Workers AI 网关](workers/cf-translate/README.md) 实现「默认本地离线、二次点击云端精译」；
- **验证升级**：AppImage / NSIS / MSI / macOS `.app.tar.gz` 均接入 `minisign` 包内验签自动升级，Windows 正式/QA 包随包部署并按 PE 闭合校验 MSVC CRT；
- **已知未实装边界**：智能擦除已完成 `PX-SMART-01` 可行性门控，因当前 LaMa 候选未通过强边缘质量与资源阈值未开放产品入口（证据见 `docs/reviews/2026-09-21-smart-erase-feasibility.md`）；Linux 实机 Wayland 合成器长时回归与 Windows/macOS 真机安装包覆盖升级仍在 CI 外按真机清单验证。

## 开发环境搭建（Ubuntu）

```bash
# 1. v2.0.0 Slint + Worker 编译与无头 X11 回归依赖
sudo apt update && sudo apt install -y \
  build-essential pkg-config libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libxcb1-dev \
  libegl1-mesa-dev libgl1-mesa-dev libclang-dev libpipewire-0.3-dev \
  libpulse-dev libgbm-dev libdrm-dev patchelf \
  xvfb xauth xclip x11-utils x11-xserver-utils libxtst6 dbus-x11 \
  python3-gi gir1.2-gtk-3.0 ffmpeg

# 2. Rust toolchain（版本号由 rust-toolchain.toml 固定，含 clippy + rustfmt）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"

# 3. Node.js 24（CI / 契约脚本 / Cloudflare Workers gateway / 共享 Vitest）
curl -fsSL https://deb.nodesource.com/setup_24.x | sudo -E bash -
sudo apt install -y nodejs
```

> 仅在维护 `apps/legacy-tauri/`（`v0.1.x` 冻结线）时额外需要 `libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` 与 `tauri-cli ^2`。

## 常用命令

原生 Windows 环境与本机门禁见 `docs/windows-development.md`；legacy 录屏 QA 需要单独的源码构建工具链。

```bash
# 启动 v2.0 Slint 原生应用
cargo run -p clippy-slint
cargo run -p clippy-slint --bin clippy-slint-qa --features qa-build

# 编译 / Clippy / 单元测试（核心 crates + Slint + 双独立 Worker）
cargo check --locked -p clippy-slint --all-targets
cargo test --locked -p clippy-core -p clippy-platform -p clippy-storage -p clippy-capture -p clippy-media -p clippy-vision -p clippy-translate -p clippy-update -p clippy-slint -- --test-threads=1
cargo clippy --locked -p clippy-slint --all-targets -- -D warnings
cargo clippy --locked --manifest-path apps/ocr-worker/Cargo.toml --target-dir target --all-targets -- -D warnings
cargo clippy --locked --manifest-path apps/translate-worker/Cargo.toml --target-dir target --all-targets -- -D warnings

# 契约测试、Workers 网关测试与 OCR/翻译脚本测试
node --test scripts/slint-release.test.mjs scripts/check-slint-ui-contracts.test.mjs workers/cf-translate/test/worker.test.mjs
python3 -B -m unittest discover -s scripts -p 'test_*.py' -v

# 完整本地门禁（core + Slint + Xvfb X11 回归；Windows / macOS 条件编译需由远程 Native Check 判定）
TMPDIR=/tmp ./scripts/ci-local.sh

# 仅在维护 v0.1.x legacy 维护线时使用：
./scripts/ci-local.sh --segment legacy --quick
```

## 架构概览

```
v2.0.0 主产品分层 (apps/slint + crates + 独立 Workers)
├── apps/slint/                         — Slint 1.19.0 原生桌面主应用（UI *.slint + src/bin/*.rs + src/app/*.rs + vendor/{skia,softbuffer,zbus}）
├── apps/ocr-worker/                    — 独立 edition=2024 workspace，PP-OCRv6 离线识字子进程（按需动态加载 onnxruntime）
├── apps/translate-worker/              — 独立 edition=2024 workspace，Argos en↔zh 本地离线翻译子进程（ct2rs / CTranslate2）
├── workers/cf-translate/               — 可选开源自部署 Cloudflare Workers AI 翻译网关（OpenAI-compatible）
└── crates/                             — UI 无关共享领域层：
    ├── clippy-core/                    — 配置、模型、21 项本地编解码与消息协议
    ├── clippy-platform/                — 跨平台能力分发（Linux X11/Wayland Portal + GNOME Shell / Windows / macOS）
    ├── clippy-storage/                 — SQLite + FTS5（敏感条目隔离检索）、真实偏移分页与压缩历史清理
    ├── clippy-capture/                 — 截图标注（17 项界面工具+Step 历史渲染/水印/圆角探测去色边/纯像素吸附/本地隐码）、全向长截图拼接、LaTeX SVG 光栅预览与配色采样
    ├── clippy-media/                   — VP9/Opus 双声源录屏会话、remux、缩略图与音频回放/TTS 解码
    ├── clippy-vision/                  — OCR 宿主调度、方向校正、3+ 列表格重建与空缺格补识、公式预处理/启发式与 rxing 扫码
    ├── clippy-ocr-protocol/            — OCR worker 二进制 IPC 与模型 SHA-256 锁定清单
    ├── clippy-translate/               — CTranslate2 本地离线引擎、OpenAI-compatible 在线翻译与系统钥匙串凭据存储
    ├── clippy-update/                  — minisign 验签自动升级（AppImage / Windows NSIS+MSI / macOS .app.tar.gz）
    └── clippy-private-files/           — 0600 / Windows DACL 私有文件权限与原子提交
```

### 以下为 legacy v0.1.x 维护线内部结构与历史数据流（仅作维护参考，位于 `apps/legacy-tauri/`）

```
├── index.html / settings.html         — 主窗口与设置
├── launcher.html                      — 键盘优先的受限动作启动器
├── pin.html / viewer.html             — Pin 与图片查看器功能岛入口
├── capture-overlay.html               — 冻结截图覆盖层入口
├── longshot-controller.html           — 长截图控制窗口入口
├── recording-control.html             — 录屏暂停、继续与停止控制窗口
├── recordings.html                    — 完整录屏与中断分段的结果/恢复库
├── js/
│   ├── api.ts / ipc-types.ts          — 类型化 IPC 边界与 serde 合同
│   ├── app.js / clipboard-react-facade.js — 主窗口路由与 React 列表 facade
│   ├── preview-panel.js / preview/    — 预览调度与分职责渲染器
│   ├── translation-*.js               — 翻译面板与设置
│   └── settings.js / theme.js         — 设置与主题
├── react/
│   ├── main/                          — 主窗口 React 局部面板与状态
│   ├── annotation/                    — 截图、Pin、查看器共享标注核心
│   ├── capture-overlay/               — 冻结画面选区、标注与选区翻译
│   ├── longshot-controller/           — 长截图控制窗口
│   ├── recording-library/             — 录屏缩略图、播放、导出、恢复合并、定位与受限删除
│   ├── launcher/                      — 动作搜索、参数、运行/取消与稳定错误状态
│   ├── viewer/                        — 无限画布图片查看器及工具
│   ├── pin/                           — 贴图、编辑与保存协议
│   └── shared/                        — i18n 与工具栏共享行为
└── styles/                            — base/components/settings/themes

Rust 后端 (apps/legacy-tauri/native/src/)
├── lib.rs / main.rs                   — Tauri 初始化与入口
├── commands.rs / commands/            — AppState 与按功能 IPC 命令
├── actions/                            — 类型化动作注册表、受限 Launcher 与领域适配器
├── clipboard_watcher.rs / storage.rs  — 剪贴板监听与 SQLite/FTS5
├── archive.rs / storage/archive.rs    — `.clippy.zip` 校验、编解码与事务合并
├── paste/ / window_controller.rs      — X11/Portal 粘贴与窗口几何
├── capture/ / screenshot.rs           — CaptureSession 与平台截图
├── recording/                         — X11/WGC/ScreenCaptureKit 帧源、时间线、编码/remux、缩略图、恢复、结果库与控制窗门控
├── pin/ / pin_window.rs               — Pin command adapter、生命周期、可信输出与窗口适配
├── translation/ / ocr.rs / ocr/       — 翻译服务；OCR facade、运行时、探测、进程与协议
└── config.rs / models.rs              — 配置与共享模型
```

### 数据流

1. `ClipboardWatcher` 独立线程每 500ms 轮询系统剪贴板（arboard）；程序化写入不必等这一轮——`clipboard_watcher/writer.rs` 写成功后敲 `wake::nudge()`，轮询等待当场结束
2. SHA-256 哈希去重 → 重复内容递增持久 `use_order` 置顶
3. 写入 SQLite `clips` 表 + 同步 `clips_fts` FTS5 虚拟表
4. `app.emit("clip-added")` / `app.emit("clip-removed")` 通知前端
5. 前端 `api.ts` 监听事件 → `react/main/clipboardStore.ts` 增量更新唯一的 React 列表

### 反向写入（select_clip）

用户选中条目 → 写入系统剪贴板 → 通过 `skip_hash` 机制让 watcher 跳过此次变更，避免重复存储。

### 窗口管理

- **main** 窗口：无边框悬浮面板（380×500），`visible: false` 启动，全局快捷键切换显隐
- **settings** 窗口：按需创建（从托盘菜单或 IPC `show_settings` 命令），不在 `tauri.conf.json` 中预声明

### 共享状态

`AppState` 通过 `app.manage()` 注入，是以下领域所有者的组合根：

| 领域 | 所有者 |
|---|---|
| 剪贴板与持久化 | `StorageEngine`、`ClipboardWatcher`、`AppConfig` |
| 主窗口 | `window_controller`、`app/window_events` 的转换与位置状态 |
| 截图与长截图 | `CaptureManager`、`CaptureModeGate`、`LongshotLifecycle`、`LongshotControllerRegistry` |
| 录屏 | `RecordingLifecycle`、`RecordingManager`、`RecordingControlRegistry` |
| Pin 与查看器 | `PinManager`、`PinWorkspacePersistence`、`PinOriginRegistry`、`ViewerManager` |
| 自动化与服务 | `PasteManager`、`TranslationService`、快捷键/Portal worker |

具体字段以 `apps/legacy-tauri/native/src/commands.rs` 和 owner 类型为准。命令 adapter 只借用 owner 并做参数转换，
不要把领域状态机重新放回 `AppState` 或 `commands.rs`。

### 前端约定

- 主界面无框架，纯 HTML/CSS/JS + ES Module `<script type="module">`
- React/TS 功能岛是 `capture-overlay/`、`longshot-controller/`、`viewer/`、`pin/` 与主窗口局部
  `main/`；`annotation/` 和 `shared/` 只提供跨岛共享核心，不持有页面生命周期
- 使用 Vite 作为开发服务器和构建工具（`apps/legacy-tauri/frontend/vite.config.mjs`）
- 业务模块只从 `api.ts` 公共 facade 导入；只有 `scripts/frontend-api-boundary.mjs` 登记的
  `api/*.ts` 领域模块允许直接访问 Tauri IPC
- 所有用户纯文本通过 React 文本节点或 `textContent` 写入 DOM；只有
  `scripts/check-html-sinks.mjs` 登记的 sink 能写 `innerHTML`，且必须先经 DOMPurify 严格清洗
- `scripts/check-html-sinks.mjs` 固定富文本 sink 数量，并禁止未登记模块导入 `@tauri-apps/*`；
  `tsconfig.js.json` 与 Promise 门禁增量覆盖 `js/preview/`、`js/settings/`
- HTML 实体解码使用隔离 `DOMParser`，禁止 `Function`/`eval` 动态执行
- 翻译 API key 只写系统 Secret Service；Wayland restore token 使用单独 0600 文件，不进入 AppConfig

## 关键设计约束

- 剪贴板监听采用轮询（~500ms），不使用系统通知机制；但**自己写入**时会唤醒轮询（`clipboard_watcher/wake.rs`），否则"截图复制完立刻 Pin"会取到上一条
- 内容去重基于 SHA-256 哈希（`content_hash` 字段 UNIQUE 约束）
- 收藏条目不受历史上限清理影响（`cleanup_old_entries` 跳过 `is_favorite = 1`）
- SQLite 数据库位于 Tauri app data 目录，`config.storage_mode` 可切换为 `"memory"`
- FTS 索引需手动同步：插入时同步写 `clips_fts`，删除时用 FTS5 `'delete'` 命令清理
- 公共 `tauri.conf.json` 不含平台专属 bundle；Linux、Windows、macOS 覆盖配置分别生成
  deb/AppImage、NSIS/MSI 与 Intel/Apple Silicon app/DMG
- legacy 前端通过 Vite 构建输出到 `apps/legacy-tauri/dist/`，Tauri 从
  `frontendDist: "../dist"` 加载静态文件

## 语言约定

- 代码注释、commit message、文档使用**中文**
- 前端 UI 文本使用**英文**
