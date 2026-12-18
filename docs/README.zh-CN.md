<p align="center">
  <img src="banner.png" alt="Clippy v2.0 Banner" width="760">
</p>

<h3 align="center">原生 Slint + Rust 全能剪贴板 · 截图标注录屏 · 按需离线 OCR 与双引擎 AI 翻译工作台</h3>

<p align="center">
  <a href="https://github.com/51hhh/Clippy/actions/workflows/build.yml"><img src="https://github.com/51hhh/Clippy/actions/workflows/build.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/51hhh/Clippy/releases/latest"><img src="https://img.shields.io/github/v/release/51hhh/Clippy?color=2563EB" alt="Release"></a>
  <a href="https://github.com/51hhh/Clippy/blob/main/LICENSE"><img src="https://img.shields.io/github/license/51hhh/Clippy" alt="License"></a>
  <a href="https://github.com/51hhh/Clippy/releases"><img src="https://img.shields.io/github/downloads/51hhh/Clippy/total" alt="Downloads"></a>
</p>

<p align="center">
  <a href="../README.md">English</a> | <strong>简体中文</strong>
</p>

<p align="center">
  <b>快速导航：</b>
  <a href="#核心架构与性能优势">性能与体积优势</a> ·
  <a href="#新版本界面全览">新界面预览</a> ·
  <a href="#核心能力与快捷键手册">快捷键与平台矩阵</a> ·
  <a href="#版本演进时间树">版本时间树</a> ·
  <a href="#安装与离线模型管理">安装与模型管理</a> ·
  <a href="#自部署免费-cloudflare-workers-ai-网关">AI 翻译网关</a> ·
  <a href="#从源码编译与验证门禁">源码开发</a>
</p>

---

> [!TIP]
> **为什么升级 Clippy v2.0.0+？** 彻底告别 WebView / Electron 驻留开销！自 v2.0.0 起主产品全面切换至 **Slint 1.19.0 + Rust** 原生架构（旧版 v0.1.x Tauri 2.12.4 冻结维护线保留于 `apps/legacy-tauri/`）。Linux 实机空闲 PSS 降至 **18–23 MiB**（对比 v0.1.x 约 151 MiB **下降约 85%**），首屏 50 条分页仅 **23.2 µs**，并通过 `runtime-only` 架构将约 **183 MB** 的离线 OCR 与翻译模型解耦为按需 SHA-256 下载，兼顾轻量安装包与完全离线能力。

## 核心架构与性能优势

### 1. 内存、体积与关键路径基准对比

| 评测维度 | v0.1.x（Tauri 2.12.4 + WebView） | v2.0.0+（Slint 1.19.0 + Rust） | 实现原理与测量口径 |
| --- | --- | --- | --- |
| **Linux 托盘空闲内存 (PSS)** | ~151 MiB | **18–23 MiB**（Skia 设置开关回落 27–33 MiB） | 零 WebView 进程；内置修补 `zbus 5.19.0` 消除 18 个空闲线程，SQLite `cache_size = 128` + `INCREMENTAL auto_vacuum` + `shrink_memory` |
| **包体与独立 Worker 体积** | 依赖系统 WebKitGTK / WebView2 壳层 | `ocr-worker` **2.3 MB** · `translate-worker` **3.6 MB** | `runtime-only` 解耦：PP-OCRv6（~38 MB）与 Argos 模型（`en-zh` 70.7 MB + `zh-en` 74.5 MB，共 ~145 MB）按需 SHA-256 下载 |
| **数据库首屏 / 全文检索** | 前端虚拟列表受 DOM 节点制约 | 首屏 50 条 **23.2 µs** · FTS5 前缀 **298 µs** | 2000 条库基准实测；短词 `<3` 字符走 LIKE 回退（**38.1 µs**）；取消 200 条硬上限，真 `OFFSET` 无限续载 |
| **图像解析与 Wayland 采帧** | 整图 PNG 重复解码与 IPC 拷贝 | PNG 头解析 **505 ns** · 长截图选区 P95 **1.4 ms** | GNOME Wayland 1× 选区直采从 37.5 ms 提速 **26.8 倍**，单帧 RGBA 由 31.64 MiB 降至 0.49 MiB |
| **离线识字准确度** | 依赖本机 Tesseract 5 CLI | PP-OCRv6 Small + PP-LCNet 行/整图方向校正 | 144 张纯文本图去空白字符错误率 **3.53% → 0.50%**；支持四向旋转、智能段落与 GFM 表格版面重建 |
| **安全去重与敏感隔离** | 同库 FTS 触发器同步 | 敏感前缀命中 **4.2 ns** · 1 MiB SHA-256 **1.56 ms** | 识别 Wayland / Windows / macOS 密码管理器隐私标记；`search_v3_no_sensitive` 隔离 FTS5 影子表并阻断敏感图贴图/编辑旁路 |

### 2. v2.0 核心新增工作流

- **多类型剪贴板与纯 Rust 富预览**：后台捕获文本、HTML、图片（SHA-256 去重）与 `tmux copy-pipe-and-cancel`（inotify 即时唤醒，禁用时原样恢复用户原按键）。按 `Tab` 展开右侧预览，内置 **21 语言词法语法高亮**、**原生 GFM Markdown 渲染**（标题、`NOTE/TIP/WARNING` 提示块、多列对比表格与代码一键复制）、HTML 安全渲染以及 **29 类结构化开发卡片**（URL、JSON、JWT、色卡、Cron、Unix 时间戳、UUID、进制与加密标识等）。
- **多屏冻结截图、净图区贴图、一键隐码与公式转 LaTeX**：
  - **渐进式 A1 截屏工具栏与统一 `UnifiedAnnotationBar`**：未激活工具时保持 `548 px` 单行胶囊，选中后按需展开子栏，撤销/重做向左伸展保持核心按钮零抖动；统一连续可拖拽粗细滑条（`px`），支持原位胶囊文字、融合式 **Style & options** 浮窗（2D L 型像素弧拟合探测窗口圆角 `R0..R32` 与边缘去色边、默认留空无损水印、纯像素局部控件吸附及 `Tab` 层级切换）、基于本地 OCR 的一键 **`Smart redact`** 敏感信息打码以及精简统一的 **`OCR` / `QR` / `LaTeX`** 识别菜单，并延续 **`LS-PASSTHROUGH-01` 桌面穿透 2D 手动长截图** 与 **VP9 + Opus 双声源区域录屏**（内置原生回放）；
  - **原位净图区贴图与原生表格 / 公式工作台**：闲置贴图移除常驻右竖条，按原选区 `1:1` 像素对齐并支持原位弹出（含 `PinOriginRegistry` 与 GNOME Shell v9 映射前就位），悬停展示 `#1c1d22f0` 顶缘微条与可滚动 `⋯`/右键菜单；切换编辑改用**独立拆离式无边框工具栏与调色窗**（贴图主窗零缩放零位移，非 GNOME Wayland 保留窗内兜底），与查看器共享 **17 项界面标注工具**（兼容历史 `Step` 修订渲染），支持 `10%` 至桌面工作区上限纯等比缩放（`>= 400%` 像素锐化）与 `Ctrl/Cmd + 滚轮` 真透明调光。**`ImageTextWindow`** 提供 `Text / Table / Translation` 三分页与 3+ 列复合表格 Markdown/TSV 导出及空白格检墨补识；**`FormulaWindow`** 支持多模态视觉模型（直连 Cloudflare Workers AI `image_url` 透传、深底反色放大预处理）及纯 Rust AST→SVG `resvg` 离线实时预览（`Raw`、`$...$`、`$$...$$`、`\[...\]`）。
- **独立编解码工具箱 & 动作启动器**：按 `` ` `` 呼出 `920×600` 独立编解码窗，支持 **21 项本地编解码/哈希/JWT/JSON/时间戳/进制解析** 与智能推荐（拆字段一键复制）；按 `Ctrl/Cmd+K` 呼出受限动作启动器。
- **双引擎离线与云端翻译**：本地离线 **CTranslate2（Argos `en ↔ zh`）** 与 **OpenAI-compatible（兼容云端 API、本地 Ollama 与开源 Cloudflare Workers AI 网关）** 统一协作，在剪贴板侧栏、文本工作台与图片识字窗全线实行 **「默认本地离线优先 → 二次点击云端精译」**，保留 `snake_case`/`CamelCase`/路径等技术标识符，凭据仅存系统钥匙串，支持内存解码原生 MP3 朗读。
- **6 套主题实时同步与双语热切换**：支持 **浅色 / 深色 / Nord / Solarized 浅色 / 玫瑰 / 午夜** 6 款主题与 **简体中文 / English** 在全部 15 扇窗口与浮动条间实时同步，并支持基于 `minisign` 验签的跨平台自动升级。

---

## 新版本界面全览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="shot-main-code-dark.png" alt="深色主题主面板与 Rust 代码高亮">
      <br><sub><b>主面板 · 代码语法高亮（深色主题）</b> · 纯 Rust 21 语言词法着色与异步图片缩略图</sub>
    </td>
    <td align="center" width="50%">
      <img src="shot-main-markdown-light.png" alt="浅色主题原生 Markdown 与表格渲染">
      <br><sub><b>主面板 · 原生 Markdown 与表格（浅色主题）</b> · 提示块、对比表格与代码芯片原生绘制</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="shot-main-translation-light.png" alt="剪贴板侧边栏双引擎实时翻译">
      <br><sub><b>主面板 · 侧栏双引擎即时翻译</b> · 本地优先与云端模型无缝切换、译文完整展示</sub>
    </td>
    <td align="center" width="50%">
      <img src="shot-capture-toolbar.png" alt="多屏截图选区与双排标注工具栏">
      <br><sub><b>多屏冻结截图 · 全新双排工具栏</b> · 标注、取色、长截图、录屏、贴图、OCR 与扫码</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="shot-codec-window.png" alt="独立编解码窗 JWT 自动解析">
      <br><sub><b>独立编解码窗（<code>`</code> 呼出）</b> · 智能识别 JWT / JSON 并按字段拆卡复制</sub>
    </td>
    <td align="center" width="50%">
      <img src="shot-settings-appearance.png" alt="设置页 6 套主题与多语言切换">
      <br><sub><b>设置页 · 6 套主题与界面语言</b> · 全 15 扇桌面窗实时预览与热同步</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="shot-settings-translation.png" alt="设置页兼容 OpenAI 与 Cloudflare Workers AI 预设模型" width="70%">
  <br><sub><b>设置页 · 兼容 OpenAI / Cloudflare Workers AI 网关</b> · 一行随机链接接入与 6 款实测模型推荐卡片</sub>
</p>

---

## 核心能力与快捷键手册

<details open>
<summary><b>1. 快捷键速查表（主面板 / 预览 / 截图 / 贴图 / 编解码 / 设置）</b></summary>

| 作用域 | 快捷键 | 功能说明 |
| --- | --- | --- |
| **全局热键** | `Alt+V`（macOS `Cmd+Shift+V`） | 呼出 / 隐藏剪贴板主面板 |
| **全局热键** | `Ctrl+2`（macOS `Cmd+2`） | 将最近可贴图条目直接 Pin 到桌面 |
| **全局热键** | `Ctrl+Shift+S`（macOS `Cmd+Shift+S`） | 启动多屏冻结截图覆盖层 |
| **列表导航** | `W` / `S` / `↑` / `↓` / `A` / `D` | 上下行选择；`A`/`D` 切换列表/收藏及展开非挤压行内动作浮层 |
| **快速回贴** | `Enter` / `Space` / `1–9` / `0` | 确认复制并自动粘贴；数字键一键快贴前 10 条 |
| **多窗协同** | `Tab` / `` ` `` / `Ctrl+K` / `Ctrl+P` | 开关右侧预览 / 打开编解码窗 / 打开动作启动器 / Pin 选中条目 |
| **即时翻译** | `Ctrl+Enter` | 触发侧栏预览翻译（本地离线优先，再按一键云端精译） |
| **贴图交互** | 滚轮 / `Ctrl(Cmd)+滚轮` | `10%`–工作区上限纯等比缩放（`>= 400%` 像素锐化） / `15%..=100%` 无黑底真透明调光 |
| **设置分页** | `Ctrl+1` ~ `Ctrl+4` | 在 通用 / 截图 / 翻译 / 关于 四页间快速切换 |
| **层级退栈** | `Esc` | 逐级退出：清空搜索 → 收起搜索 → 关扫码弹窗/浮层 → 关预览 → 隐藏窗口 |

</details>

<details>
<summary><b>2. 跨平台系统支持与发布签名矩阵</b></summary>

| 平台 | 截图与窗口抓取 | 快捷键与自动粘贴 | 音频与录屏回放 | 安装格式与签名/升级验证 |
| --- | --- | --- | --- | --- |
| **Linux x64** | X11 · GNOME Shell v9 / PipeWire · KDE KWin · Sway | X11 热键 + XTest · Wayland GlobalShortcuts / RemoteDesktop Portal | PulseAudio / PipeWire-Pulse | `.deb`（`postrm` 卸载清理 `models/`）· `.AppImage`（宿主 PipeWire + `minisign` 验签） |
| **Windows x64** | Windows Graphics Capture (WGC) | 原生热键 + `SendInput` | WASAPI 系统声 / 麦克风 / 混音 | NSIS & MSI（WiX 卸载清理 `models/` · 随包部署并 PE 闭合校验 MSVC CRT） |
| **macOS Arm / Intel** | ScreenCaptureKit (12.3+) · CoreGraphics | 原生热键 + `CGEvent` 授权探测 | CoreAudio · 系统声 (13+) / 麦克风 (15+) | DMG + `.app.tar.gz`（Ad-Hoc 代码签名 + `minisign` 更新源验签） |

</details>

<details>
<summary><b>3. 系统数据流与 10 Crate 模块化架构树</b></summary>

```mermaid
flowchart LR
    CB["系统剪贴板"]
    CW["ClipboardWatcher\n(文本 → HTML → 图片 · 敏感标记识别)"]
    TMUX["tmux copy-mode"]
    TW["TmuxWatcher\n(inotify)"]
    DB[("SQLite + FTS5\n(search_v3_no_sensitive)")]
    CORE["10 个共享 Rust Crates\n(core / platform / storage / capture / media / vision / translate / update)"]
    SLINT["Slint 1.19.0 原生桌面端\n(apps/slint · 15 扇窗口与浮动条)"]
    OCRW["clippy-ocr-worker\n(ONNX Runtime · 按需 PP-OCRv6)"]
    TRW["clippy-translate-worker\n(CTranslate2 · 按需 Argos en↔zh)"]
    CF["Cloudflare Workers AI / OpenAI 兼容端点"]

    CB -- "500ms 轮询 + 自写唤醒" --> CW
    CW -- "SHA-256 去重" --> DB
    TMUX -- "copy-pipe-and-cancel" --> TW
    TW -- "CLOSE_WRITE" --> DB
    DB <--> CORE
    CORE <--> SLINT
    SLINT <--> OCRW
    SLINT <--> TRW
    CORE -. "二次点击云端精译" .-> CF
    CORE -- "select_clip / 自动粘贴" --> CB
```

```text
apps/slint/              # 主产品 v2.0.0+ Slint 1.19.0 原生桌面端（ui/*.slint + src/bin/*.rs + app/*.rs）
apps/ocr-worker/         # 独立 edition=2024 workspace，按需动态加载 ONNX Runtime 执行 PP-OCRv6
apps/translate-worker/   # 独立 edition=2024 workspace，基于 ct2rs (CTranslate2) 加载 Argos en↔zh
workers/cf-translate/    # 开源零配置 Cloudflare Workers AI 翻译网关（OpenAI-compatible）
crates/
├── clippy-core/         # AppConfig v3、数据模型、21 项本地 codec 引擎与消息协议
├── clippy-platform/     # 部署身份、跨平台截图/粘贴/长截图/热键分发与 OS 隐藏剪贴板探测
├── clippy-storage/      # SQLite + FTS5（敏感隔离）、真 OFFSET 分页、压缩历史与修订持久化
├── clippy-capture/      # 17 项界面标注(+Step兼容)、水印、R0..R32 圆角/去色边/像素吸附、隐码、LaTeX SVG 与 2D 长截图拼接
├── clippy-media/        # VP9 + Opus 双声源录屏、WebM remux、缩略图、原生回放与 MP3 朗读解码
├── clippy-vision/       # OCR 调度队列、四向校正、3+ 列表格布局与空白格补识、公式预处理及 rxing 扫码
├── clippy-ocr-protocol/ # OCR Worker 二进制 IPC 与 PP-OCRv6 SHA-256 锁定清单
├── clippy-translate/    # 本地 CTranslate2 + OpenAI-compatible 路由与系统钥匙串凭据存储
├── clippy-update/       # minisign 验签跨平台自动升级（含 Windows \\?\ 路径规范化）
└── clippy-private-files/# 0600 / Windows DACL 私有文件权限与原子提交
apps/legacy-tauri/       # v0.1.x Tauri 2.12.4 冻结维护线（日常 CI 不默认构建）
```

</details>

---

## 版本演进时间树

```text
2026-04-26  v0.1.0 ── 起步：SQLite/FTS5 存储、剪贴板监听与自动粘贴原型
               │
2026-04-28  v0.1.8 ── 富文本预览面板 + 12 项安全审计修复 + 独立收藏页签
               │
2026-05-03  v0.1.13 ─ 29 种内容智能嗅探 + 编解码面板 + 294 项测试覆盖
               │
2026-09-03  v0.1.20 ─ 多屏冻结截图 + Pin 画布 + 高分屏画质修复 + 翻译合流
               │
2026-10-19  v0.1.21 ─┬─ [冻结维护线] apps/legacy-tauri/（Tauri 2.12.4，安全加固封板）
                     │
2026-12-05  v2.0.0 ──┴─ ★ [原生主线] Slint 1.19.0 + 10 Rust Crate 重铸
                        │  脱离 WebView · 空闲 PSS 18–23 MiB · 贴图内联 17 工具
                        │  四向长截图 · VP9/Opus 录屏原生回放 · PP-OCRv6 离线识字
                        │
2026-12-11  v2.0.1 ── 桌面穿透 2D 全向手动长截图（LS-PASSTHROUGH-01）
               │       runtime-only 模型解耦（安装包减负 ~183 MB）
               │       CTranslate2 离线 + CF 网关双引擎 · 原生 Markdown 富预览
               │       方案 B 语义图标重构 · OS 隐藏剪贴板与 FTS5 隐私隔离
               │
2026-12-18  v2.0.2 ── ★ [当前发布] 三端统一标注栏 · 离线隐码 · 2D 圆角去色边
                          1:1 原位贴图 · 满屏纯等比缩放 · 拆离式零抖动编辑栏
                          GNOME Shell v9 · 视觉表格网格 · 纯 Rust 离线 LaTeX 预览
```

| 时间 | 版本节点 | 关键演进与技术里程碑 |
| --- | --- | --- |
| `2026-04-26` | **`v0.1.0`** | 项目初始化：SQLite + FTS5 存储、基础剪贴板轮询、全局热键与自动粘贴 |
| `2026-04-27` | **`v0.1.3 – v0.1.7`** | `Esc` 退出流优化、SVG 图标重构、开机自启动治理与 GNOME 托盘双图标修复 |
| `2026-04-28` | **`v0.1.8 – v0.1.10`** | 富文本预览面板上线、12 项安全审计修复、收藏独立数据源与竞态消除 |
| `2026-05-03` | **`v0.1.11 – v0.1.13`** | 新增 29 种内容智能识别、编解码工具面板上线、单测覆盖扩展至 294 项 |
| `2026-05` | **`v0.1.15 – v0.1.16`** | AppImage Wayland 兼容改善、短输入 LIKE + FTS 前缀融合搜索与去重置顶 |
| `2026-08 ~ 09` | **`v0.1.17 – v0.1.20`** | 全屏冻结截图选区、Pin 贴图画布、多屏高分屏重采样与翻译主线合流 |
| `2026-10-19` | **`v0.1.21`** | `v0.1.x` 维护线安全封板（URL SSRF fail-closed、tmux 0600 私有备份与 DEB 修复） |
| `2026-12-05` | **`v2.0.0`** | **Slint 1.19.0 + Rust 原生架构发布**：PSS 降至 **18–23 MiB**，交付贴图内联 17 工具、四向长截图、VP9/Opus 原生录屏回放与 PP-OCRv6 |
| `2026-12-11` | **`v2.0.1`** | **桌面穿透 2D 全向手动长截图（`LS-PASSTHROUGH-01`）**、`runtime-only` 模型按需解耦、CTranslate2 + CF 网关双引擎、方案 B 语义图标、原生 Markdown、表格版面重建、OS 敏感剪贴板与 `search_v3_no_sensitive` FTS 隔离 |
| `2026-12-18` | **`v2.0.2`** | 三端统一标注工具栏与融合样式浮窗、2D 圆角圆弧拟合与透明通道去色边、纯像素吸附与离线 `Smart redact`、**1:1 原位贴图与满屏纯等比缩放**、拆离式零抖动编辑栏、GNOME Shell v9、视觉表格网格与空白格补识及 **纯 Rust 离线 LaTeX 公式预览** |

---

## 安装与离线模型管理

前往 [Releases](https://github.com/51hhh/Clippy/releases/latest) 下载对应平台安装包（Linux `.deb`/`.AppImage`、Windows `NSIS`/`MSI`、macOS Apple Silicon/Intel `DMG`）：

```bash
# Debian / Ubuntu（覆盖升级自动保留 models/，首次从 v0.1.x 升级自动备份至 before-slint-v0.2）
sudo dpkg -i clippy_*.deb

# Linux AppImage（免安装直跑）
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

- **按需离线模型（`runtime-only`）**：v2.0.0+ 安装包内置轻量 `clippy-ocr-worker`（ONNX Runtime CPU）与 `clippy-translate-worker`（CTranslate2）运行时，不再捆绑大体积模型，也不依赖 Python 或 Tesseract。首次使用时在 **设置 → 截图 / 翻译 → 离线模型** 按需一键下载 **PP-OCRv6（~38 MB）** 或 **Argos `en-zh`/`zh-en`（合计 ~145 MB）**，全程按仓库锁定 `SHA-256` 流式校验。
- **升级保留与卸载清理**：Linux `.deb`（`DEBIAN/postrm`）、Windows MSI（WiX `CustomAction`）与 NSIS 均支持覆盖升级保留已下载模型、彻底卸载自动清理 `models/` 目录且不误删历史数据库与设置；macOS 与 AppImage 亦可在设置页或命令行执行 `clippy-slint --clean-models` 一键清理。
- **签名提示**：Windows 正式包随包部署并校验 MSVC CRT（未配商业证书时采用临时自签名，可能出现 SmartScreen 提示）；macOS 正式包采用 Ad-Hoc 签名，首次打开如需授权请在「系统设置 → 隐私与安全性」中放行。详见 [Slint 使用说明](../apps/slint/README.md)。

<details>
<summary>仅维护旧版 v0.1.x（apps/legacy-tauri/）用户的 Tesseract 5 说明</summary>

`v0.1.x` 冻结维护线使用本机 Tesseract 5 执行 OCR（不影响 v2.0.0+ Slint）：

```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS（Homebrew）
brew install tesseract
```

</details>

---

## 自部署免费 Cloudflare Workers AI 网关

想要零成本体验高质量多语种与长难句精译？使用仓库内置 [`workers/cf-translate/`](../workers/cf-translate/README.md) 部署专属 OpenAI 兼容网关，免费使用 Cloudflare Workers AI **每天 10,000 Neurons** 额度（默认 `gemma4` 约 **3,000 次/天**，`glm` 约 **3,800 次/天**，叠加 24 小时 Edge Cache 重复原文零消耗）：

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

> [!IMPORTANT]
> 首次在浏览器打开部署后的 Worker 根路径 `/` 时，内置 SQLite Durable Object 会生成唯一随机地址 `https://<你的域名>/s/clippy_.../v1`。服务端仅存储 SHA-256 哈希，**明文仅在首次访问展示一次，刷新即永久隐藏**，请当场复制保存（后续代码同步重部署会保持原地址不变）。

1. **部署个人 Worker（三选一）**：
   - **方式 A · 导入仓库（推荐）**：Fork 本仓库 → Cloudflare Dashboard → **Workers & Pages → Create → Workers → Import a repository** → Production branch 选 `main`，**Root directory** 填 `workers/cf-translate`，Build command 留空，Deploy command 填 `npx wrangler deploy`，环境变量/密钥全部留空 → **Save and Deploy**。
   - **方式 B · 一键 Deploy 按钮**：点击上方 **Deploy to Cloudflare**（若浏览器遇 GitHub API 限流，请改用方式 A）。
   - **方式 C · 命令行**：执行 `cd workers/cf-translate && npx wrangler login && npx wrangler deploy`。
2. **可选绑定自定义域名（国内直连）**：在 Worker → **Settings → Domains & Routes → Add → Custom Domain** 绑定托管于 Cloudflare DNS 的子域名（如 `translate.yourdomain.com`），保留 `/s/clippy_.../v1` 路径不变即可国内直连。
3. **接入 Clippy 与双引擎接力**：打开 **Clippy 设置 → 翻译 → 兼容 OpenAI**，粘贴随机地址（API Key 留空）→ 点击 **测试连接并拉取模型** → 任选下方 6 张实测模型卡片并启用保存。同时启用 **本地离线 (CTranslate2)** 与 **兼容 OpenAI** 时，剪贴板侧栏、文本工具箱与图片识字窗均**默认本地优先**，完成后按钮切换为 **使用云端翻译**，再点一次即可立即云端精译。

### 实测推荐模型与免费额度对照

| 别名（`Model` 填此项） | Workers AI 模型 ID | 实测特点与每日免费额度估算 |
| --- | --- | --- |
| `auto` / `gemma4` | `@cf/google/gemma-4-26b-a4b-it`（非思考） | **综合性价比推荐（默认）**：~1.2–2.4s、256K 上下文，文学韵味与技术/生物医药术语兼优（约 3.3 Neurons/次，~3,000 次/天） |
| `glm` / `eco` | `@cf/zai-org/glm-4.7-flash`（非思考） | **极致额度 / 默认兜底**：<2s、131K 上下文，工程术语稳定且消耗最低（约 2.6 Neurons/次，~3,800 次/天） |
| `sealion` / `gemma` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | **极速稳态亚太**：~0.8–1.3s 极稳低延迟，中/英/日与东南亚语种流利（约 9.6 Neurons/次，~1,040 次/天） |
| `qwen` / `pro` | `@cf/qwen/qwen3.8-27b`（非思考） | **中英雅译与专业旗舰**：262K 上下文，中文雅致与云原生/专业术语表现出色（约 21 Neurons/次，~475 次/天） |
| `gemma4-deep` / `literary` | `@cf/google/gemma-4-26b-a4b-it`（开启思考） | **文学韵味精译**：深度推敲诗词、习语、双关与反讽语气（~12–25s，约 28 Neurons/次，~355 次/天） |
| `mistral` / `eu` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | **欧洲语种与长文档**：128K 上下文，法/德/西等欧洲语及长技术文档稳健（约 10.4 Neurons/次，~960 次/天） |

<details>
<summary>查看随机链接重置方法与本地实测评测脚本（npm run bench）</summary>

- **重置随机链接**：
  - 保留旧链接时：`curl -X POST https://<你的域名>/s/<旧token>/rotate` 立即轮换；
  - 丢失旧链接（保留自定义域名）：Cloudflare Dashboard → Worker → **Settings → Variables and Secrets** 新增明文变量 `TOKEN_EPOCH`（如 `2`）→ **Save and Deploy** → 重新访问 `/` 一次领取新链接；
  - 彻底重置：在 Dashboard 删除 Worker 后重建。
- **模型对比基准脚本**：
  ```bash
  cd workers/cf-translate
  WORKER_URL="https://translate.yourdomain.com/s/clippy_.../v1" npm run bench
  ```
完整运维细节见 [workers/cf-translate/README.md](../workers/cf-translate/README.md)。

</details>

---

## 从源码编译与验证门禁

前置要求：Rust 工具链（见根目录 `rust-toolchain.toml`）、Node.js ≥ 22.12（契约与发布脚本）及目标平台开发依赖。

```bash
# Ubuntu / Debian（编译 v2.0 Slint 原生桌面端，无需 libwebkit2gtk-4.1-dev）
sudo apt install -y \
  build-essential pkg-config libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libxcb1-dev \
  libegl1-mesa-dev libgl1-mesa-dev libclang-dev libpipewire-0.3-dev \
  libpulse-dev libgbm-dev libdrm-dev patchelf

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cargo run -p clippy-slint --release
```

```bash
# 运行当前宿主完整门禁（共享 Rust Crates、Slint、双独立 Worker、UI/发布契约、CF 网关单测、共享 Vitest 与 X11 桌面回归）
TMPDIR=/tmp ./scripts/ci-local.sh

# 仅维护 v0.1.x 冻结维护线时使用：
./scripts/ci-local.sh --segment legacy --quick
```

更多开发与架构文档：[CLAUDE.md](../CLAUDE.md) · [AGENTS.md](../AGENTS.md) · [架构说明](architecture.md) · [CI/CD 门禁](CI.md) · [Windows 开发指南](windows-development.md) · [参考项目取舍](reference-project-guidance.md)。

## 贡献、致谢与协议

欢迎提交 Issue 讨论需求或通过 Pull Request 参与贡献（分支命名与 Conventional Commits 规范见 [AGENTS.md](../AGENTS.md)）。

- [Slint](https://slint.dev/) — Clippy v2.0.0+ 采用的原生桌面 UI 工具包
- [arboard](https://github.com/1Password/arboard) · [rusqlite](https://github.com/rusqlite/rusqlite) · [ashpd](https://github.com/bilelmoussaoui/ashpd) · [rxing](https://github.com/rxing-core/rxing) — 跨平台剪贴板、SQLite、XDG Portal 与条码识别
- ONNX Runtime · CTranslate2 — 支撑按需离线 PP-OCRv6 与 `en ↔ zh` 本地翻译
- [Tauri](https://tauri.app/) · [highlight.js](https://highlightjs.org/) · [marked](https://marked.js.org/) · [DOMPurify](https://github.com/cure53/DOMPurify) — 旧版 v0.1.x 维护线技术栈（`apps/legacy-tauri/`）

本项目基于 [MIT](../LICENSE) 许可证开源。
