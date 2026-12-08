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
- **富文本预览** — 按 `Tab` 键展开预览侧栏：
  - 代码高亮 — 纯 Rust 词法着色，自动识别 21 种编程语言
  - Markdown 渲染 — 多特征评分检测，原生渲染 GFM 表格、列表与代码块
  - HTML 安全渲染 — 净化渲染富文本内容并安全抓取网页元数据
  - 图片预览 — 内联 PNG 预览，显示分辨率信息并支持打开查看器/编辑器
- **即时搜索** — SQLite FTS5 全文搜索（独立索引并自动隔离敏感条目）
- **悬浮面板** — 原生 Slint 无边框弹出窗口，全局快捷键唤起，失焦自动隐藏
- **键盘驱动** — 完整键盘导航、Vim 风格按键 (`WASD`)、快捷键与动作启动器 (`Ctrl/Cmd+K`)
- **编解码工具箱** — 独立编解码窗（`` ` `` 切换），内置 Base64/URL/HTML/Unicode/Hex/ROT13、MD5/SHA、JSON/JWT/URL 解析、时间戳与进制转换（共 21 项并支持智能推荐）
- **全局快捷键** — X11 / Windows / macOS 原生全局快捷键（`global-hotkey`）与 Wayland（XDG GlobalShortcuts Portal / gsettings）
- **自动粘贴** — X11 恢复原目标窗口；Wayland 复用 RemoteDesktop Portal 持久会话，不可用时安全回退为仅复制
- **截图与录屏工作流** — 多显示器冻结选区、窗口命中、移动/缩放，支持四向自动长截图、QR/条码识别（`rxing`）与 VP9 + Opus 双声源区域录屏及原生库内回放
- **Pin 与图片编辑** — 文本、图片、截图统一贴图工作区与画布编辑器，支持对象标注、模糊/马赛克、像素特效、撤销重做与图像调整；根图与累计操作由本机数据库管理，文件和剪贴板只输出当前扁平 PNG，旧版自包含工程 PNG 仍可导入
- **离线 OCR 与双引擎翻译** — 随包内置 `clippy-ocr-worker`（按需下载 PP-OCRv6 Small 模型）与双引擎翻译：本地离线 **CTranslate2**（按需下载 `en ↔ zh` Argos 模型）+ **OpenAI-compatible** 在线/自托管接口（兼容主流云端 API、本地 Ollama 与仓库内置 [Cloudflare Workers AI 网关](../workers/cf-translate/README.md)），支持语言自动识别、按优先级自动互转、系统钥匙串密钥、超时重试与敏感文本拦截
- **6 款主题** — 亚麻、石墨、极地、晒纸、玫瑰、深夜（所有打开窗口实时同步）
- **收藏夹** — 置顶重要条目，不受历史清理影响
- **自动更新** — 内置基于 `minisign` 验签的 GitHub Releases 自动更新
- **国际化** — 中文 / 英文，支持设置页实时切换

## 安装

前往 [Releases](https://github.com/51hhh/Clippy/releases/latest) 下载 Linux `.deb`/`.AppImage`、Windows NSIS/MSI，或 macOS Intel/Apple Silicon DMG。

```bash
# Debian / Ubuntu
sudo dpkg -i clippy_*.deb

# AppImage
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

**v2.0.0 Slint 安装包按需离线 OCR 与翻译：** 安装包采用 `runtime-only` 分发，随包内置 `clippy-ocr-worker`（ONNX Runtime CPU 运行时）与 `clippy-translate-worker`（CTranslate2 运行时）；首次使用可在设置页按需下载约 38 MB 的 PP-OCRv6 Small 模型及 Argos `en ↔ zh` 离线翻译模型到固定用户目录并校验 SHA-256（覆盖升级保留、卸载自动清理），无需安装 Python 或 Tesseract。详见 [Slint 使用说明](../apps/slint/README.md)。

**v0.1.x 冻结维护线（`apps/legacy-tauri/`）OCR：** 依赖本机 Tesseract 5：

```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS（Homebrew；也支持 MacPorts）
brew install tesseract
```
*（仅 `v0.1.x` legacy 需要本机 Tesseract；v2.0.0 Slint 安装包与运行不依赖 Tesseract 或 Python。）*

## 自部署 Cloudflare Workers AI 免费翻译网关

如果你想零成本接入高质量多语种 AI 翻译，可直接使用仓库 [`workers/cf-translate/`](../workers/cf-translate/README.md) 部署专属的 OpenAI 兼容网关，充分利用 Cloudflare Workers AI **每天免费 10,000 Neurons** 额度（按默认 `gemma4` 估算约 **3,000 次/天**，`glm` 约 **3,800 次/天**，叠加 24 小时 Edge Cache 重复原文零消耗）：

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

### 从现有仓库创建个人 Worker 并接入 Clippy

> 完整图文/运维细节见 [workers/cf-translate/README.md](../workers/cf-translate/README.md)。

1. **创建你的 Worker（三选一）**：
   - **方式 A · 从仓库导入（最推荐）**：先 Fork 本仓库 → 登录 Cloudflare Dashboard → **Workers & Pages → Create → Workers → Import a repository** → Production branch 选 `main`，**Root directory** 填 `workers/cf-translate`，Build command 留空，Deploy command 填 `npx wrangler deploy`，环境变量/密钥全部留空 → **Save and Deploy**。
   - **方式 B · 一键 Deploy 按钮**：点击上方 **Deploy to Cloudflare**（无需填环境变量或锁定模型；若遇浏览器端 GitHub 限流提示 URL 无效，改用方式 A）。
   - **方式 C · 命令行**：执行 `cd workers/cf-translate && npx wrangler login && npx wrangler deploy`。
2. **领取一行随机连接地址（重要注意事项）**：
   - 部署后在浏览器**首次**打开 Worker 根地址（`https://clippy-translate.<你的子域>.workers.dev/`），内置 SQLite Durable Object 会生成形如 `.../s/clippy_.../v1` 的随机地址。
   - ⚠️ **地址只在首次访问时展示一次**（服务端仅存 SHA-256 哈希，刷新即永久隐藏，**请当场复制保存**）。
   - 后续仓库同步或自动重部署**不会**刷新该地址，原有随机链接可持续使用。
   - **如何在 Cloudflare 中重置地址**：
     - 保留旧链接：发送 `curl -X POST https://<你的域名>/s/<旧token>/rotate` 立即轮换。
     - 已丢失旧链接（最推荐，保留自定义域名）：Cloudflare Dashboard → Worker → **Settings → Variables and Secrets → Add** 新增/修改明文变量 **`TOKEN_EPOCH`**（例如 `2`）→ **Save and Deploy** → 重新打开根路径 `/` 一次即可领取新地址。
     - 彻底重置：在 Dashboard → **Settings → Delete** 删除 Worker 后重新创建（需重新绑定域名）。
3. **绑定自定义域名（实现国内直连访问）**：
   - `*.workers.dev` 在国内通常无法直接访问。将域名托管在 Cloudflare DNS 后，进入 Worker → **Settings → Domains & Routes → Add → Custom Domain** 绑定子域名（如 `translate.yourdomain.com`）。
   - 等待 1–2 分钟自动生成 DNS 与 SSL 证书后，把链接前缀改成自定义域名即可国内直连（路径中的 `/s/clippy_.../v1` 令牌**不用变**）：`https://translate.yourdomain.com/s/clippy_.../v1`。
4. **在 Clippy 设置页配置链接与「默认本地、二次点击云端」体验**：
   - 打开 **Clippy 设置 → Translation**：在 **Provider** 选择 **OpenAI-compatible（兼容 OpenAI）**，在 **Endpoint** 粘贴随机连接地址（API Key 留空），点击 **Test & Fetch Models**，从 6 张实测推荐卡片（默认 `gemma4` / 额度王 `glm` / 极速 `sealion` / 专业 `qwen` / 文学 `gemma4-deep` / 欧语 `mistral`）中按需切换，设置 **Alternate Languages**（如 `1: zh`, `2: en`），开启 **Enable** 并保存。
   - 若同时启用 **Local Offline (CTranslate2)** 与 **OpenAI-compatible**，Clippy 在**剪贴板侧边预览**（文本与图片 OCR + `Ctrl+Enter`）、**文本工具箱**与**图片 OCR 识字窗口**均**默认优先本地翻译**；完成后按钮切换为 **使用云端翻译（Use Cloud / Cloud Translate）**，再点一次即可立刻调用云端 AI 精译。

### 实测推荐模型与适用场景

| 别名（`Model` 填此项） | Workers AI 模型 ID | 实测适用场景与性价比 |
|---|---|---|
| `auto` / `gemma4` | `@cf/google/gemma-4-26b-a4b-it`（非思考） | **综合性价比推荐（默认）**：~1.2–2.4s、256K 上下文，韵味/反讽/CS与生物医药术语/日译中兼优（约 3.3 Neurons/次，~3,000 次/天） |
| `glm` / `eco` | `@cf/zai-org/glm-4.7-flash`（非思考） | **极致额度 / 默认兜底**：<2s、131K 上下文，工程术语准确且安全稳健（约 2.6 Neurons/次，~3,800 次/天） |
| `sealion` / `gemma` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | **极速稳态亚太**：响应延迟最稳（~0.8–1.3s），中/英/日与东南亚语种流利（约 9.6 Neurons/次，~1,040 次/天） |
| `qwen` / `pro` | `@cf/qwen/qwen3.8-27b`（非思考） | **中英雅译与专业旗舰**：262K 上下文，中文雅致与云原生/生物医药术语最精准（约 21 Neurons/次，~475 次/天） |
| `gemma4-deep` / `literary` | `@cf/google/gemma-4-26b-a4b-it`（开启思考） | **文学韵味精译**：深度推敲诗词意象、双关与反讽语气（约 12–25s，约 28 Neurons/次，~355 次/天） |
| `mistral` / `eu` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | **欧洲语种与长文档**：128K 上下文，法/德/西等欧洲语及长技术文档稳健（约 10.4 Neurons/次，~960 次/天） |

可用仓库自带的评测脚本实测各模型耗时、代码/URL 保真与译文对比：
```bash
cd workers/cf-translate
CLOUDFLARE_ACCOUNT_ID="你的AccountID" CLOUDFLARE_API_TOKEN="你的Token" npm run bench
# 或直接用随机连接地址评测已部署 Worker（无需单独填 API Key）：
WORKER_URL="https://clippy-translate.<你的子域>.workers.dev/s/clippy_.../v1" npm run bench
```

## 从源码构建

前置要求：Rust 工具链（见根目录 `rust-toolchain.toml`）、Node.js ≥ 22.12（发布与契约脚本）及平台系统开发库。

```bash
# Ubuntu / Debian 编译 Clippy v2.0.0 Slint 的系统依赖
sudo apt install -y \
  build-essential pkg-config libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libxcb1-dev \
  libegl1-mesa-dev libgl1-mesa-dev libclang-dev libpipewire-0.3-dev \
  libpulse-dev libgbm-dev libdrm-dev patchelf

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cargo run -p clippy-slint --release
```

完整的 QA / 发布打包步骤（含 `clippy-ocr-worker`、`clippy-translate-worker` 与 `cargo-packager`）见 [apps/slint/README.md](../apps/slint/README.md)。*（仅在需要编译 `v0.1.x` Tauri 冻结维护线 `apps/legacy-tauri/` 时才需安装 `libwebkit2gtk-4.1-dev` 等 Tauri v2 依赖并运行 `./scripts/ci-local.sh --segment legacy`。）*

## 技术栈

| 层 | 技术 |
|----|-----|
| UI 框架 | Slint 1.19.0 + FemtoVG / Skia Software（v2.0.0+）；Tauri 2.12.4 + WebView（`v0.1.x` legacy） |
| 核心与平台 | Rust — `arboard`, `rusqlite`, `sha2`, `image`, `rxing`, `ashpd`, `global-hotkey` |
| Worker 与 AI | `clippy-ocr-worker`（ONNX Runtime CPU / PP-OCRv6）、`clippy-translate-worker`（CTranslate2）、可选 [Cloudflare Workers AI 网关](../workers/cf-translate/README.md) |
| 数据库 | SQLite + FTS5（独立 FTS5 虚表，严格排除敏感条目） |
| 打包构建 | Cargo workspace + `cargo-packager`（`deb`、`AppImage`、`NSIS`、`MSI`、`DMG`） |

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
    DB[("SQLite + FTS5\n(敏感条目隔离)")]
    CORE["共享核心与平台层\n(crates/*)"]
    SLINT["Slint 原生桌面端\n(apps/slint)"]
    OCRW["clippy-ocr-worker\n(PP-OCRv6 ONNX)"]
    TRW["clippy-translate-worker\n(CTranslate2 / 云端 AI)"]
    TRAY["系统托盘与全局快捷键"]
    TMUX["tmux copy-mode"]
    TW["TmuxWatcher\n(inotify)"]

    CB -- "500ms 轮询" --> CW
    CW -- "SHA-256 去重" --> DB
    TMUX -- "copy-pipe-and-cancel" --> TW
    TW -- "inotify CLOSE_WRITE" --> DB
    DB <--> CORE
    CORE <--> SLINT
    SLINT <--> OCRW
    SLINT <--> TRW
    TRAY -- "切换 / 设置" --> SLINT
    CORE -- "select_clip / 自动粘贴" --> CB
```

## 项目结构

```
apps/slint/                     # 主产品 v2.0.0+ Slint 原生桌面应用
├── src/
│   ├── bin/                    # clippy-slint.rs 与 clippy-slint-qa.rs
│   ├── lib.rs / app.rs         # 事件循环、托盘、快捷键与状态协调
│   └── app/                    # 剪贴板、截图、长截图、录屏、Pin、设置、识字与工具窗
├── ui/                         # Slint 组件与 12 扇窗口/浮动条 (*.slint)
├── i18n/                       # Gettext PO 多语言词库 (zh-CN)
└── Packager*.toml              # 正式版与 QA 版打包清单

apps/ocr-worker/                # 独立 PP-OCRv6 离线识字子进程（ONNX Runtime CPU）
apps/translate-worker/          # 独立离线翻译子进程（CTranslate2 / ct2rs）
workers/cf-translate/           # 可选 OpenAI 兼容 Cloudflare Workers AI 翻译网关
crates/                         # UI 无关共享领域层（共 10 个 crate）
├── clippy-{core,platform,storage,capture,media}/
└── clippy-{vision,ocr-protocol,translate,update,private-files}/

apps/legacy-tauri/              # 冻结的 v0.1.x Tauri v2 + ES Module/React 维护线
```

## 开发

```bash
cargo run -p clippy-slint                                         # 运行 v2.0 Slint 原生应用
cargo test --locked -p clippy-core -p clippy-platform -p clippy-storage -p clippy-slint -- --test-threads=1
cargo clippy --locked -p clippy-slint --all-targets -- -D warnings
node --test scripts/slint-release.test.mjs scripts/check-slint-ui-contracts.test.mjs workers/cf-translate/test/worker.test.mjs
TMPDIR=/tmp ./scripts/ci-local.sh                                 # v2.0 完整门禁（共享 Rust 层 + Slint + X11 回归）
./scripts/ci-local.sh --segment legacy --quick                    # 仅在维护 v0.1.x 时检查 legacy
```

## 贡献

欢迎贡献！请先开 Issue 讨论你想做的改动。

1. Fork → 创建分支 (`git checkout -b feat/my-feature`)
2. 提交更改 (`git commit -m 'feat: add feature'`)
3. 推送 → Pull Request

## 致谢

- [Slint](https://slint.dev/) — Clippy v2.0.0+ 采用的原生 UI 工具包
- [arboard](https://github.com/1Password/arboard) — 跨平台剪贴板库
- [rusqlite](https://github.com/rusqlite/rusqlite) — Rust 的 SQLite 绑定
- [ashpd](https://github.com/bilelmoussaoui/ashpd) — XDG Portal 绑定
- [Tauri](https://tauri.app/) · [highlight.js](https://highlightjs.org/) · [marked](https://marked.js.org/) · [DOMPurify](https://github.com/cure53/DOMPurify) — 旧版 v0.1.x 技术栈（`apps/legacy-tauri/`）

## 许可证

[MIT](../LICENSE)
