# CI/CD 文档

## 概览

本项目使用 GitHub Actions 进行持续集成、真机 QA 产物交付和正式发布。仓库共有五个 workflow 文件（含两个可复用子 workflow）：

| Workflow | 文件 | 触发条件 | 用途 |
|----------|------|----------|------|
| CI Check | `.github/workflows/build.yml` | push/PR 到 `dev`/`main` | 代码质量检查与 X11 回归 |
| Native QA Packages | `.github/workflows/native-qa.yml` | 手动触发 | 四架构 QA 包与 Ubuntu 24 运行证据 |
| Package Slint macOS QA | `.github/workflows/slint-macos-qa.yml` | `workflow_call` | `native-qa.yml` 复用的 macOS Slint QA 打包 |
| Slint Release Package Worker | `.github/workflows/slint-release-package.yml` | `workflow_call` | `release.yml` 复用的三平台 Slint 正式打包 |
| Release  | `.github/workflows/release.yml` | push `v*.*.*` 标签 | v2.0 Slint / legacy 发布打包、验签与 Draft |

### 四层验证证据

| 层级 | 入口 | 覆盖 | 明确不覆盖 |
|---|---|---|---|
| 本地完整门禁 | `./scripts/ci-local.sh` | 当前宿主 core/platform/storage/Slint v2.0 路径（含契约测试、共享 Vitest、workers 网关与 X11 回归） | legacy 维护兼容、非宿主 `cfg` 分支和真实目标桌面 |
| 可选交叉检查 | `CLIPPY_CROSS_CHECK=1 ./scripts/ci-local.sh` | 工具链可达的非宿主编译期问题 | 目标平台测试、原生 API 运行和桌面行为 |
| 同 SHA 原生 CI | `.github/workflows/build.yml` | Ubuntu、Windows、macOS 原生 check/clippy/test | 安装包、签名信任、权限和混合 DPI |
| Native/人工 QA | `.github/workflows/native-qa.yml` + [`native-qa.md`](native-qa.md) | QA 包、运行 smoke 和真实桌面场景 | 单元测试与静态合同门禁 |

这些证据不能互相替代，跳过项不计为通过。PR 先记录本地门禁，再核对同一个 40 位 SHA 的三项原生
CI；只有真实安装包和桌面交互可以关闭 Native/人工 QA 项。

## CI Check（build.yml）

### 触发条件
- push 到 `dev` 或 `main` 分支
- PR 目标为 `dev` 或 `main`
- 手动触发（workflow_dispatch）

### 检查步骤

| 步骤 | 命令 | 说明 |
|------|------|------|
| 脚本与网关契约 | `verify-recording-codec-supply-chain.mjs` / `verify-xcap-patch.mjs` / `check-gnome-extension.sh` / `node --test` | 核对录屏供应链、xcap patch、GNOME 扩展 v10 语法与清单、Slint 发布与 UI/i18n 契约、`workers/cf-translate`（Bearer-only `/v1`）网关及 `scripts/test_*.py` |
| 共享发布脚本 Vitest | `apps/legacy-tauri/frontend` (`npm ci` + 6 个 Vitest 用例) | 验证 `windows-qa-runtime`、`qa-build-info`、`release-backend`、`slint-workspace`、`toolchain-pinning`、`rust-audit-workflow` |
| Rust 格式与静态检查 | `cargo fmt` / `cargo check --all-targets` / `cargo clippy --all-targets -- -D warnings` | 检查共享 crates、`apps/slint` 与 `apps/ocr-worker` / `apps/translate-worker`，所有 warning 视为 error |
| Rust 单元测试与 X11 回归 | `cargo test` + `xvfb-run` Slint X11 测试（FemtoVG & `linux-release` Skia Software） | 共享层、双独立 Worker 及无头 X11 下默认与 `winit-skia-software` 交互回归 |
| Rust 依赖审计 | `cargo-audit 0.22.2`（固定官方二进制 SHA-256） | 以进程退出码审计根 `Cargo.lock`、`apps/ocr-worker/Cargo.lock`、`apps/translate-worker/Cargo.lock` 与 `apps/legacy-tauri/native/vendor/xcap/Cargo.lock`，拒绝 RustSec vulnerability |
| 原生平台检查 | Windows & macOS `cargo check/clippy/test` | 另跑 `verify-recording-codec-supply-chain.mjs`、`verify-xcap-patch.mjs`、`slint-release.test.mjs`、`check-slint-ui-contracts.test.mjs`、`worker.test.mjs` 与 `scripts/test_*.py` |
| legacy 录屏原型 | 手动 `legacy_recording_prototype=true` | 仅维护旧原型时编译，不属于 v2.0 默认门禁 |

### 环境
- **Runner**: Linux 使用 `ubuntu-22.04` 作为最低构建基线；原生编译门禁使用 `windows-latest` 与 `macos-latest`
- **系统依赖**: Linux 安装 Slint/winit 所需的构建工具、fontconfig/freetype、xkbcommon、Wayland/XCB/EGL/OpenGL、`libclang-dev`、`libpipewire-0.3-dev`、`libpulse-dev`、`libgbm-dev`、`libdrm-dev`、`patchelf` 及无头 X11 回归所需的 `xvfb`/`xauth`/`xclip`/`ffmpeg` 等开发测试包；默认不再安装 `libwebkit2gtk` 等 Tauri legacy 依赖
- **Node.js 24**: 用 `apps/legacy-tauri/frontend/package-lock.json` 恢复共享 Vitest 与脚本依赖，不编译 legacy Tauri 前端，也不打包 WebView
- **Rust**: `rust-toolchain.toml` 固定的 1.98.0（含 clippy + rustfmt 组件）；升级需在同一提交中验证格式、三平台原生门禁与打包链路
- **缓存**: `Swatinem/rust-cache@v2`（同时缓存 `.`、`apps/ocr-worker` 与 `apps/translate-worker` 的 `target`）

普通 CI 不构建 `apps/legacy-tauri/`。Windows 与 macOS 保留既有 required-check
名称，内容均为 core/platform/storage/Slint 与双 Worker 原生 Rust 检查；legacy 维护证据须从显式维护入口单独记录。
安装包构建仍在独立 Native QA / Release workflow 中执行，避免每次 push 重复生成约 190 MB
测试产物。

`Recording Codec Prototype` 保留旧版 VP9 原型矩阵，但只在手动 workflow 勾选
`legacy_recording_prototype` 时运行。它使用 `ubuntu-22.04`、`windows-latest`、
GitHub 当前定义为 arm64 的 `macos-15`，以及 `macos-15-intel` runner。Ubuntu x64 与 macOS ARM
使用仓库固定 SHA-256 的 libvpx 预编译归档；Windows MSVC 与 macOS Intel
启用 `recording-vp9-source-build`，从固定 SHA-256 的 libvpx v1.16.0 源码归档编译。矩阵核对 vendored
绑定、第三方许可证、feature Clippy、VP9/Opus mux、单轨分段和可恢复双轨 session 测试；Windows
目标使用 `recording-windows-av-qa`，同时编译 WGC/WASAPI 产品接线。会话测试还会强制终止独立
子进程，验证已提交 WebM 前缀可恢复、未提交尾段被清理。该结果只服务 legacy 维护，不能计为 Slint
v2.0 录屏接入证据。
Windows 源构建使用 MSYS2 make/diffutils/Perl/NASM 和 MSBuild；Intel 安装 NASM，两者均由 Rust
`llvm-tools` 完成静态库符号重写。
runner 架构以
[GitHub-hosted runners reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
为准。

## Native QA Packages（native-qa.yml）

在 GitHub Actions 中选择待测 ref 并手动运行。`backend` 默认是 `slint`；只有选择 `legacy` 或 `all`
才安装 Tauri/Node/WebView 构建依赖。两条路径都保留 14 天并上传绑定完整 commit SHA 的安装包：

- Ubuntu 22 构建的 x64 deb 与已移除宿主 Wayland/PipeWire ABI 库的 AppImage；
- 临时自签名并核对 Authenticode 的 Windows x64 NSIS 与 MSI；
- ad-hoc 签名的 macOS Apple Silicon DMG；
- ad-hoc 签名的 macOS Intel DMG。

Linux 产物先装入 tar 以保留 AppImage 执行权限。每套产物均含 `QA-BUILD.txt` 与 `SHA256SUMS.txt`；同一
run 还会上传 `qa-record-templates-<SHA>`，其中是绑定该 SHA、应用版本和九个目标环境的结构化记录模板。
Linux 包由 Ubuntu 22.04 构建后，独立的 Ubuntu 24.04 runner 下载同一 tar、校验 SHA-256，并强制执行
AppImage X11 窗口几何、首帧和单实例 smoke；smoke 缺依赖或缺产物会失败，不会静默跳过。

Linux x64 QA 包使用 `recording-wayland-qa`（包含既有 X11 VP9 原型），Windows x64 QA 包使用
`recording-windows-av-qa`（组合 VP9 源构建、WASAPI 与 Opus/WebM）。Windows job 安装固定源码构建所需的 MSYS2、make、diffutils、Perl、
NASM、MSBuild 和 Rust `llvm-tools-preview`；macOS QA job 同样安装 `llvm-tools-preview`，Intel runner
再安装 NASM，供源码构建的 libvpx 完成静态库符号重写。Windows 与 Linux 一起运行录屏编码供应链
校验。三类平台产物都在 `QA-BUILD.txt` 写入实际 `recording_feature`；macOS 还记录 12.3 最低系统
版本。这些设置只存在于手动 Native QA workflow；普通 CI、默认 Cargo feature 和正式 release workflow
均不启用录屏。

这些安装包明确是 `unsigned-qa-only`、`self-signed-qa-only` 或 `ad-hoc-qa-only`，只用于功能测试。
Windows QA 包可验证 Authenticode 摘要与 signer 一致，但不具备公共 CA 信任，也不能用于 Tauri updater
签名验收。当前正式 release 的 macOS 包同样采用 Ad-Hoc 签名，能验证
产物完整性与架构，但不具备 Developer ID、公证或 Gatekeeper 公共信任；发布说明必须明确这一限制。

Slint QA 使用独立应用 ID、可执行文件与数据命名空间，生成 deb/AppImage、NSIS/MSI 和 app/DMG；
能打包只证明产物边界，平台服务尚未全部接入前仍不能当成功能完整验收。legacy QA 仅在显式选择时生成。

### 原生 runner 证据

本地分支推送并完成 CI 后，用完整 commit SHA 校验三个必需 job，避免把旧 workflow、其它分支或只有
Linux 的 run 误记为跨平台通过：

```bash
node scripts/verify-native-ci.mjs \
  --repo 51hhh/Clippy \
  --sha <40位commit SHA> \
  --output native-ci-evidence.md
```

校验器只读取 GitHub check-runs API；仅当 `Check (ubuntu-22.04)`、
`Native Check (windows-latest)` 和 `Native Check (macos-latest)` 对该 SHA 都是
`completed/success` 时返回 0。输出的 Markdown 可直接归档到任务验证记录。公开仓库无需 token；受限
环境或私有仓库可通过 `GITHUB_TOKEN` / `GH_TOKEN` 提供只读权限，脚本不会打印 token。

录屏 VP9 原型还须在同一 SHA 上额外核对三项 `Recording Codec Prototype (...)` success。当前
`verify-native-ci.mjs` 只判定发布既有的三个必需 job，不会把原型矩阵误算成发布原生 job 或产品
录屏验收。

Native QA 之后的权限、焦点、输入注入、混合 DPI、Spaces 和 Wayland compositor 行为按
[`native-qa.md`](native-qa.md) 生成结构化真机记录；CI 绿色不能替代这些场景。

### 本地复现

原生 Windows 使用 `./scripts/ci-windows.ps1`，默认 `Current` 只跑 core + Slint。维护旧录屏时显式使用
`-Segment Legacy -RecordingQa`；`FrontendOnly` 与单一 `Core`/`Legacy`/`Slint` 都只是部分证据。
环境与证据边界见 [`windows-development.md`](windows-development.md)。

```bash
# 完整本地门禁（推荐）
./scripts/ci-local.sh

# 开发期快速定位；单一子集只能形成部分证据
./scripts/ci-local.sh --segment core
./scripts/ci-local.sh --segment legacy --quick
./scripts/ci-local.sh --segment slint

# 需要同时复核旧版兼容时才使用；会重新生成 Tauri/Node 前端产物
./scripts/ci-local.sh --segment all

# 可选：已安装对应目标/工具链时增加交叉 lint；不能替代原生 runner
CLIPPY_CROSS_CHECK=1 ./scripts/ci-local.sh

# legacy 可视 smoke 仅用于旧版维护
CLIPPY_APPIMAGE_SMOKE=1 ./scripts/ci-local.sh --segment legacy

# 格式检查
cd apps/legacy-tauri/native && cargo fmt -- --check

# Lint
cd apps/legacy-tauri/native && cargo clippy --all-targets -- -D warnings

# Rust 测试
cd apps/legacy-tauri/native && cargo test

# 前端测试
cd apps/legacy-tauri/frontend && npx vitest run
```

`ci-local.sh` 默认 `current` 运行 core/platform/storage、Slint（`apps/slint`）、双独立 Worker（`apps/ocr-worker` / `apps/translate-worker`）、`check-gnome-extension.sh`（v10）、`workers/cf-translate` 网关测试、Slint 发布与 UI/i18n 契约、OCR/翻译打包 Python 单测、6 项共享 Vitest 套件（含 `rust-audit-workflow.test.js`）与 X11 桌面回归（设置 `CLIPPY_TEST_SKIA=1` 或 `SLINT_SKIA_CACHE` 时追加 `linux-release` Skia Software X11 回归），构成 v2.0 当前宿主完整
门禁。legacy 段仍保留 Cargo、X11、IPC/HTML、Node、DOM/Canvas/布局与 Vite 检查，但只有
`--segment legacy` 或 `--segment all` 才执行；`--quick` 也只适用于这两种旧版维护模式。

## Release（release.yml）

### 触发条件
- push 符合 `v*.*.*` 格式的 tag（例如 `v2.0.0`）
- `scripts/resolve-release-backend.mjs` 负责唯一的 SemVer 路由：低于 `v0.2.0` 选择 `legacy-tauri`（Tauri 2.12.4），
  `v0.2.0` 预发布及以上（含 `v2.0.0`）选择 `slint`（Slint 1.19.0），并由 `scripts/slint-release.mjs` 与 `.github/workflows/slint-release-package.yml` 执行多平台正式打包。

### 流程

```
v2.0+ (Slint):
check-version → release-preflight ─┬→ build-slint (linux-x64 / windows-x64 / macos-aarch64) ─┐
                                   └→ prepare-slint-intel-ocr → build-slint-macos-intel ────┴→ update-slint-release (draft + minisign feed)

< v0.2.0 (legacy Tauri):
check-version → release-preflight ─┬→ build-linux / build-windows / build-macos ─→ update-release
```

#### 1. check-version
- 使用受测脚本 `scripts/resolve-release-backend.mjs` 校验 SemVer tag，并输出 version、backend、framework 与 framework version
- **Slint 路径**（`>= v0.2.0`）：运行 `node scripts/slint-release.mjs check "v$TAG_VERSION"`，校验 `apps/slint/Cargo.toml`、`apps/slint/Packager.toml`、`apps/slint/Packager.qa.toml`、`apps/ocr-worker/Cargo.toml`、`apps/translate-worker/Cargo.toml` 及所有 `crates/*/Cargo.toml` 版本与 tag 一致
- **legacy 路径**（`< v0.2.0`）：验证 tag、`apps/legacy-tauri/native/tauri.conf.json`、`apps/legacy-tauri/native/Cargo.toml` 三处版本完全一致
- 验证 `CHANGELOG.md` 存在精确的 `## vX.Y.Z` 标题，且 tag commit 可从 `main` 或 `dev` 到达

#### 2. release-preflight
- 使用完整 tag SHA 核对 `CI Check` 的 Ubuntu、Windows、macOS 三项原生门禁均为成功
- updater 私钥缺失时停止；Windows PFX 成对配置，未配置时选择自签名模式
- macOS Intel/ARM 固定启用并采用 Ad-Hoc 签名，不依赖 Apple Developer 凭据

#### 3. build-linux
- 安装系统依赖 + Rust + Node.js
- 在 Ubuntu 22.04 上使用 `tauri-apps/tauri-action@v1` 构建
- 产出：deb 包 + AppImage + updater 签名
- 上传到 `release-linux-x64` workflow artifact，不提前创建 GitHub Release

#### 4. build-windows
- 在 `windows-latest` x64 runner 上生成 NSIS 与 MSI
- NSIS 安装程序作为 Windows updater 入口
- 优先使用仓库 PFX；未配置时在 runner 的个人证书库生成临时自签名代码签名证书，不写入 Root 信任库
- 自签名模式只在临时 runner 的 `LocalMachine\TrustedPeople` 中信任该证书公钥，使 Authenticode 必须
  严格返回 `Valid`；验证后同时删除个人证书与临时信任。两种模式都核对 signer thumbprint，仍拒绝
  无签名、哈希不匹配和错误 signer，并在 Release Notes 标注
  SmartScreen/未知发布者风险

#### 5. build-macos
- 在 `macos-latest` ARM64 runner 上分别编译 `aarch64-apple-darwin` 与 `x86_64-apple-darwin`
- 通过 `signingIdentity: "-"` 使用 Tauri 官方支持的 Ad-Hoc 签名，并验证 `codesign --strict` 与
  `Signature=adhoc`
- 上传前用 `lipo` 核对可执行文件与矩阵目标架构一致；产物不做 Developer ID 签名或 Apple 公证
- 产出两个架构的 DMG，以及 updater 使用的 `.app.tar.gz` 和签名

#### 6. 发布汇总与更新清单（`update-slint-release` / legacy `update-release`）
- **Slint 正式路径**：`update-slint-release` 汇总 `linux-x64`（deb/AppImage）、`windows-x64`（NSIS/MSI）、`macos-aarch64` / `macos-x64`（DMG/`.app.tar.gz`）产物，使用 `minisign` 校验证书签名与构建账本（`node scripts/slint-release.mjs verify-draft`），生成包含离线按需模型说明（`runtime-only`）与更新源文件的 GitHub Release Draft；
- **legacy 路径**：等待四个目标构建完成并汇总原生产物，从 `CHANGELOG.md` 提取变更记录，生成包含固定四平台目标的 `latest.json` 后发布。

### 发版检查清单

> **每次发版前必须确认以下事项：**

1. **版本号全仓一致**：
   - Slint v2.0+ 通过 `node scripts/slint-release.mjs check "vX.Y.Z"` 校验 `apps/slint/Cargo.toml`、`Packager.toml`、`Packager.qa.toml`、`apps/ocr-worker/Cargo.toml`、`apps/translate-worker/Cargo.toml` 与所有 `crates/*/Cargo.toml` 均为 `x.y.z`（legacy 发版另外检查 `apps/legacy-tauri/native/{tauri.conf.json,Cargo.toml}`）
   - Git tag → `vx.y.z`
2. **CHANGELOG.md** 包含 `## vx.y.z` 章节
3. **同一 commit SHA 的 CI Check 通过**（release preflight 会再次调用 GitHub check-runs API）
4. **Updater Secrets 已配置**：
   - `TAURI_SIGNING_PRIVATE_KEY`（及 `minisign` 签名私钥配置）
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
5. **macOS 签名限制已确认**：
   - Intel 与 Apple Silicon 均固定构建，不需要 Apple Secrets。
   - `signingIdentity: "-"` / Ad-Hoc 代码签名只提供完整性标识，不提供 Developer ID 身份、公证或 Gatekeeper 信任。
   - 首次打开时用户可能需要在“系统设置 → 隐私与安全性”中手动允许；发布说明必须保留该警告。
6. **Windows 代码签名模式已确认**：
   - updater 签名只验证更新包完整性，不是 Windows Authenticode 签名。
   - `WINDOWS_CERTIFICATE`（含代码签名私钥的 `.pfx` Base64）
   - `WINDOWS_CERTIFICATE_PASSWORD`（PFX 导出密码）
   - 两项都没有时，release 生成临时自签名代码签名证书；它只能验证文件签名完整性，不建立公共信任，
     SmartScreen 仍可能显示未知发布者。发布说明必须保留该警告。
   - release 会检查证书私钥、代码签名 EKU 和有效期，以 SHA-256 + RFC 3161 时间戳签名，并在上传前
     验证 NSIS/MSI 的 Authenticode 摘要及 signer thumbprint；临时自签名公钥只在 runner 的
     `LocalMachine\TrustedPeople` 中短暂存在，使校验必须严格返回 `Valid`，随后立即删除。证书不进入
     Root 信任库，任何其它状态都会阻止发布 Windows 产物。

### 发版命令

```bash
# 1. 统一更新版本（crates/*/Cargo.toml + apps/{slint,ocr-worker,translate-worker}/Cargo.toml + apps/slint/Packager*.toml）
node scripts/slint-release.mjs check "vX.Y.Z"
# 2. 更新 CHANGELOG.md（确保存在精确的 "## vX.Y.Z" 章节）
# 3. 显式暂存本次版本文件和 CHANGELOG，避免带入无关工作区文件
git add CHANGELOG.md crates apps/slint apps/ocr-worker apps/translate-worker
git commit -m "release: vX.Y.Z"

# 4. 打 tag
git tag -a vx.y.z -m "vx.y.z: 简要说明"

# 5. 推送
git push origin dev
git push origin vx.y.z
```

### 产出物

| 格式 | 文件名 | 说明 |
|------|--------|------|
| DEB | `Clippy_{version}_amd64_ubuntu22.deb` | Ubuntu 22.04+ 安装包 |
| AppImage | `Clippy_{version}_amd64_ubuntu22.AppImage` | Ubuntu 22.04+ 可执行文件 |
| NSIS | `Clippy_{version}_x64-setup.exe` | Windows 10/11 安装与自动更新 |
| MSI | `Clippy_{version}_x64.msi` | Windows 10/11 管理式安装 |
| DMG | `Clippy_{version}_aarch64.dmg` | Ad-Hoc 签名的 Apple Silicon 安装包 |
| DMG | `Clippy_{version}_x64.dmg` | Ad-Hoc 签名的 Intel Mac 安装包 |
| macOS updater | `Clippy_{version}_{arch}.app.tar.gz` | Ad-Hoc 签名的自动更新包 |
| Linux updater 固定名 | `Clippy_{version}_amd64.AppImage` | 与 ubuntu22 AppImage 相同，供 manifest 使用 |

### 自动更新

发布流程由 [`scripts/generate-updater-manifest.mjs`](../scripts/generate-updater-manifest.mjs) 与 [`scripts/slint-release.mjs`](../scripts/slint-release.mjs) 生成经过 `minisign` 签名验证的 `latest.json`：Slint 正式包与 legacy 维护线沿用同一套 `OS-ARCH` 目标路由与签名摘要校验，避免生成死链接或缺失签名（具体目标矩阵见 `scripts/slint-release.mjs` 与 `scripts/generate-updater-manifest.mjs`）。

## 常见 CI 失败原因

| 错误 | 原因 | 修复 |
|------|------|------|
| `cargo fmt -- --check` 失败 | 代码未格式化 | 根目录及 `apps/{ocr-worker,translate-worker}` 执行 `cargo fmt` |
| `cargo clippy` 失败 | 代码有 warning | 按 clippy 提示修复（含 `apps/slint` 与双独立 worker） |
| Release 版本验证失败 | tag 不是 SemVer、`slint-release.mjs check` 发现清单版本不一致、CHANGELOG 缺章节或 tag 不在发布分支 | 同步所有 Crate/Packager 版本、CHANGELOG 或 tag 来源 |
| UI 契约 / 网关 / GNOME / Vitest 失败 | Slint `.slint`/PO 映射缺漏、Workers 网关、GNOME 扩展 v10 或发布/审计脚本单测不通过 | 本地执行 `bash scripts/check-gnome-extension.sh`、`node --test scripts/*.test.mjs workers/cf-translate/test/worker.test.mjs` 或共享 Vitest 套件（含 `rust-audit-workflow.test.js`）复现 |
| 默认依赖图缺少 `pipewire v` 或 vendored `libspa` | GNOME Wayland 快路径被裁掉或 Jammy 兼容补丁失效 | 恢复非可选 PipeWire 依赖，并在 Ubuntu 22/24 重跑编译和真机性能验证 |
| macOS Ad-Hoc 校验失败 | `.app` 没有严格签名、不是 `Signature=adhoc` 或架构不匹配 | 检查 macOS 覆盖配置、目标 triple 与 Tauri bundle 输出 |
| NSIS/macOS `.sig` 缺失 | Tauri updater 私钥未配置或构建未生成 updater artifact | 检查 `TAURI_SIGNING_PRIVATE_KEY*` 与 `createUpdaterArtifacts` |
| Windows 签名门禁失败 | PFX 只配置一项、证书无私钥/代码签名 EKU、已过期，或安装包签名无效 | 成对修复 `WINDOWS_CERTIFICATE*`，或全部移除以使用明确标注的临时自签名模式 |

### 为什么默认包仍可在 Ubuntu 22.04 构建

Linux 默认目标直接编译 Mutter/PipeWire 快路径。仓库内固定的 `libspa 0.9.2` 补丁只消除
上游对 PipeWire 0.3.65 结构字段的无条件假设，因此可以使用 Jammy 官方 0.3.48 开发头文件，
同时链接从 Jammy 至新发行版都提供的 `libpipewire-0.3.so.0`。CI 正向检查 PipeWire 和补丁均
出现在默认依赖图；deb 显式依赖宿主运行库，AppImage 则在最终封装后确认没有捆入构建机的
Wayland/PipeWire ABI 库，避免与新系统的 Mesa、SPA 插件和配置混载。
