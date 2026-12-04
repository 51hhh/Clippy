<p align="center">
  <img src="banner.png" alt="Clippy Banner" width="600">
</p>

<p align="center">
  <strong>轻量、极速的跨平台剪贴板管理器</strong>
</p>

<p align="center">
  <a href="https://github.com/51hhh/Clippy/actions/workflows/build.yml">
    <img src="https://github.com/51hhh/Clippy/actions/workflows/build.yml/badge.svg" alt="CI">
  </a>
  <a href="https://github.com/51hhh/Clippy/releases/latest">
    <img src="https://img.shields.io/github/v/release/51hhh/Clippy?color=blue" alt="Release">
  </a>
  <a href="https://github.com/51hhh/Clippy/blob/main/LICENSE">
    <img src="https://img.shields.io/github/license/51hhh/Clippy" alt="License">
  </a>
  <a href="https://github.com/51hhh/Clippy/releases">
    <img src="https://img.shields.io/github/downloads/51hhh/Clippy/total" alt="Downloads">
  </a>
</p>

<p align="center">
  <a href="../README.md">English</a> | <a href="README.zh-CN.md">中文</a>
</p>

---

Clippy 安静地驻留在系统托盘，后台监听剪贴板变化，让你通过一个快捷键即可搜索和回溯所有复制过的内容——文本、HTML、图片。

Clippy v2.0.0 采用原生 **Slint 1.19.0 + Rust** 构建（不再依赖 WebView / Electron）；旧版 v0.1.x **Tauri 2.12.4** 维护线保留于 `apps/legacy-tauri/`。

## 截图展示

<table>
  <tr>
    <td align="center"><img src="image1.png" width="300"><br><sub>剪贴板列表</sub></td>
    <td align="center"><img src="image4.png" width="500"><br><sub>代码预览 + 语法高亮</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="image2.png" width="300"><br><sub>设置面板 + 主题切换</sub></td>
    <td align="center"><img src="image3.png" width="500"><br><sub>图片预览 + 设置窗口</sub></td>
  </tr>
</table>

## 功能特性

- **多类型剪贴板** — 自动捕获文本、HTML 和图片，SHA-256 哈希去重
- **tmux 集成** — 通过 `copy-pipe-and-cancel` 捕获 tmux copy-mode 复制内容，inotify 事件驱动即时检测，禁用时恢复用户原按键
- **富文本预览** — 按 `Tab` 键展开预览面板：
  - 代码高亮 — 自动检测 21 种编程语言，highlight.js 渲染
  - Markdown 渲染 — 多特征评分检测，支持 GFM 语法
  - HTML 安全渲染 — DOMPurify 过滤后的富文本预览
  - 图片预览 — 内联 PNG 预览，显示分辨率信息
- **即时搜索** — SQLite FTS5 全文搜索，毫秒级响应
- **悬浮面板** — 无边框弹出窗口，全局快捷键唤起，失焦自动隐藏
- **键盘驱动** — 完整键盘导航，支持 Vim 风格按键 (WASD)
- **编解码工具箱** — Base64/URL/HTML/Unicode/Hex/ROT13、MD5/SHA、JSON/JWT/URL 解析、时间戳与进制转换
- **全局快捷键** — 同时支持 X11（`tauri-plugin-global-shortcut`）和 Wayland（XDG Portal / gsettings）
- **自动粘贴** — X11 恢复原目标窗口；Wayland 复用 RemoteDesktop Portal 持久会话，不可用时安全回退为仅复制
- **截图工作流** — 多显示器冻结选区、窗口命中、移动/缩放，可直接复制/保存/Pin/编辑；本地 OCR 后仅发送文字翻译
- **Pin 与图片编辑** — 文本、图片、截图统一贴图控件，支持对象标注、模糊/马赛克、撤销重做和图像调整；根图与累计操作由本机数据库管理，文件和剪贴板只输出当前扁平 PNG。同一像素再次进入 Clippy 可恢复对应版本，旧版自包含工程 PNG 仍可导入
- **翻译集成** — LibreTranslate-compatible/OpenAI-compatible 服务、Secret Service 密钥、超时重试和敏感内容保护
- **6 款主题** — 亚麻、石墨、极地、晒纸、玫瑰、深夜
- **收藏夹** — 置顶重要条目，不受历史清理影响
- **自动更新** — 内置更新器，从 GitHub Releases 获取新版本
- **国际化** — 中文 / 英文

## 安装

前往 [Releases](https://github.com/51hhh/Clippy/releases/latest) 下载 Linux `.deb`/`.AppImage`、Windows NSIS/MSI，或 macOS Intel/Apple Silicon DMG。

```bash
# Debian / Ubuntu
sudo dpkg -i clippy_*.deb

# AppImage
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

**v2.0.0 Slint 安装包离线 OCR：** 安装包内置 PP-OCRv6 Small 检测/识别、PP-LCNet 行方向与按需整图方向模型，无需安装 Python 或 Tesseract；可选 EdgeGNN 段落分割见 [Slint 使用说明](../apps/slint/README.md)。

**v0.1.x 及无随包模型的源码构建 OCR：** 图片文字识别使用 Tesseract 5。“一键安装”仅在 Linux 展示；其他平台会显示对应的手动安装命令：

```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS（Homebrew；也支持 MacPorts）
brew install tesseract
```

Windows 请安装当前 Tesseract 5 构建后重启 Clippy。Clippy 依次探测 `CLIPPY_TESSERACT_PATH`、未来随包 sidecar、进程 `PATH` 和 Linux/macOS/Windows 常见安装位置；未找到时其他功能仍正常工作，仅 OCR 不可用。

## 从源码构建

前置要求：Rust 工具链、Node.js ≥ 22.12、Tauri v2 系统依赖。

```bash
sudo apt install -y \
  libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev pkg-config xdg-utils

cargo install tauri-cli --version "^2"

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cd apps/legacy-tauri/frontend && npm install && cd ../../..
cargo tauri build --config apps/legacy-tauri/native/tauri.ci.conf.json
```

构建产物：`target/release/bundle/`

> **提示**：本地构建覆盖配置会关闭 updater 签名，因此不需要发布私钥；正式发布仍使用基础配置与 `TAURI_SIGNING_PRIVATE_KEY`。若预构建的 deb 在你的系统上无法运行（如系统库版本不匹配），从源码编译可确保完全兼容。

## 技术栈

| 层 | 技术 |
|----|-----|
| 框架 | Slint 1.19.0（v2.0.0+）；Tauri 2.12.4（v0.1.x 维护线） |
| 后端 | Rust — arboard, rusqlite, sha2, image, ashpd |
| 前端 | 原生 HTML / CSS / JS (ES Modules) |
| 预览 | highlight.js · marked · DOMPurify |
| 数据库 | SQLite + FTS5 |
| 构建 | Vite（多页面） |

## 架构

当前模块所有权、截图/Pin/翻译流程和平台边界见 [architecture.md](architecture.md)。

2026-09-17 的完整结构、平台分支与约束审阅见
[结构与平台边界审阅](reviews/2026-09-17-architecture-platform-review.md)，对应的分阶段整改任务见
[架构与平台约束整改计划](superpowers/plans/2026-09-17-architecture-hardening-plan.md)。

PixPin 168 项能力与当前实现的代码、默认交付和验证差距见
[PixPin 功能差距与后续路线](reviews/2026-09-18-pixpin-feature-gap-roadmap.md)。

参考项目（Flashot/Translator）的截图、翻译和授权设计取舍见 [reference-project-guidance.md](reference-project-guidance.md)。

```mermaid
flowchart LR
    CB["系统剪贴板"]
    CW["ClipboardWatcher\n(文本 → HTML → 图片)"]
    DB[("SQLite + FTS5")]
    BE["Rust 后端\n(Tauri IPC)"]
    FE["前端\n(列表 + 预览)"]
    TRAY["系统托盘"]

    CB -- "500ms 轮询" --> CW
    CW -- "SHA-256 去重" --> DB
    CW -- "事件通知" --> FE
    FE -- "invoke" --> BE
    BE -- "查询 / 写入" --> DB
    TRAY -- "切换 / 设置" --> BE
    FE -- "select_clip" --> CB
```

## 项目结构

```
apps/legacy-tauri/frontend/   # legacy Tauri 前端（v0.1.x）
├── index.html                # 主面板（列表 + 预览）
├── settings.html             # 设置窗口
├── js/
│   ├── api.ts                # 类型化 Tauri IPC 公共 facade
│   ├── api/                  # clipboard/capture/pin/viewer/settings 受控 IPC 边界
│   ├── ipc-types.ts          # Rust serde 数据合同
│   ├── app.js                # 入口 + 键盘路由
│   ├── clipboard-react-facade.js # React 列表的稳定 facade
│   ├── preview-panel.js      # 预览状态与检测调度
│   ├── preview/              # 代码、元数据、格式、内容和加密渲染器
│   ├── search-bar.js         # 搜索 UI
│   └── settings.js           # 设置逻辑
├── react/main/               # 列表状态、虚拟化与行渲染
├── styles/                   # CSS
└── i18n/                     # 中文、英文

apps/legacy-tauri/native/src/                # Rust 后端
├── lib.rs                    # 应用初始化 + 插件注册
├── commands.rs               # AppState 与兼容 re-export
├── commands/                 # 剪贴板、设置、tmux、截图、OCR、URL 命令
├── clipboard_watcher.rs      # 剪贴板轮询线程
├── storage.rs                # SQLite/FTS5 核心与搜索
├── storage/                  # 清理维护、统计、URL 缓存和存储测试
├── config.rs                 # JSON 配置
├── models.rs                 # 数据模型
├── gsettings_shortcuts.rs    # Wayland 快捷键
├── tray_icon.rs              # 主题自适应托盘图标
├── paste/                    # X11、Wayland Portal、仅复制协调器
├── capture/                  # CaptureSession、多显示器覆盖层与选区动作
├── pin/                      # 统一 PinManager 与窗口生命周期
└── translation/              # 服务适配器、错误、request-id 和密钥环

apps/slint/                   # Slint 原生桌面应用（v2.0.0+）
├── src/main.rs               # Rust 入口
├── ui/                       # Slint 组件
└── slint-project.json        # 语言版本与主 UI
```

## 开发

```bash
cd apps/legacy-tauri/frontend && npx tauri dev --config ../native/tauri.conf.json
cargo run -p clippy-slint                    # v2.0 Slint 原生应用
cd apps/legacy-tauri/native && cargo check --all-targets     # 编译检查
cd apps/legacy-tauri/native && cargo test                   # 单元测试
cd apps/legacy-tauri/native && cargo clippy --all-targets -- -D warnings  # Lint
cd apps/legacy-tauri/frontend && npx vitest run # 前端测试
./scripts/ci-local.sh                        # v2.0 完整门禁（共享 Rust 层 + Slint）
./scripts/ci-local.sh --segment legacy       # 仅在维护 v0.1.x 时重建旧版
```

## 贡献

欢迎贡献！请先开 Issue 讨论你想做的改动。

1. Fork → 创建分支 (`git checkout -b feat/my-feature`)
2. 提交更改 (`git commit -m 'feat: add feature'`)
3. 推送 → Pull Request

## 致谢

- [Tauri](https://tauri.app/) — 更小、更快、更安全的桌面应用框架
- [Slint](https://slint.dev/) — Clippy v2.0.0+ 采用的原生 UI 工具包
- [arboard](https://github.com/1Password/arboard) — 跨平台剪贴板库
- [rusqlite](https://github.com/rusqlite/rusqlite) — Rust 的 SQLite 绑定
- [ashpd](https://github.com/bilelmoussaoui/ashpd) — XDG Portal 绑定
- [highlight.js](https://highlightjs.org/) — 语法高亮
- [marked](https://marked.js.org/) — Markdown 解析器
- [DOMPurify](https://github.com/cure53/DOMPurify) — HTML 净化器

## 许可证

[MIT](../LICENSE)
