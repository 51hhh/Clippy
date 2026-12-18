# Clippy — AI Agent 速查指引

## 项目简介
Clippy 是跨平台轻量剪贴板管理器。自 **v2.0.0** 起主应用已正式切换为 **Slint 1.19.0 + Rust** 原生桌面实现（[apps/slint/](apps/slint/)），内置基于独立进程 [apps/ocr-worker/](apps/ocr-worker/) 的 PP-OCRv6 离线识字，并与 [crates/](crates/) 下的 10 个共享 Rust crate 解耦分层；`apps/legacy-tauri/` 仅作为 `v0.1.x` 冻结维护线保留。
详细架构与数据流见 [CLAUDE.md](CLAUDE.md)；设计文档见 [docs/superpowers/specs/](docs/superpowers/specs/)。

## 常用命令
```bash
cargo run -p clippy-slint                  # 当前 v2.0 Slint 原生应用
TMPDIR=/tmp ./scripts/ci-local.sh          # 本地完整门禁（core + Slint，NTFS/FUSE 宿主环境传 TMPDIR=/tmp）
./scripts/ci-local.sh --segment legacy --quick # 维护旧版 v0.1.x 时检查 legacy（跳过生产构建）
./scripts/ci-windows.ps1                   # 原生 Windows 默认门禁，Linux smoke 另验
./scripts/ci-windows.ps1 -Segment Legacy -RecordingQa # 追加 legacy Windows 录屏 QA feature 门禁
cargo clippy --locked -p clippy-slint --all-targets -- -D warnings # Slint 应用 Lint
cargo clippy --locked --manifest-path apps/ocr-worker/Cargo.toml --target-dir target --all-targets -- -D warnings # OCR worker Lint
(cd apps/translate-worker && cargo clippy --locked --target-dir ../../target --all-targets -- -D warnings) # 翻译 worker Lint
./scripts/check-gnome-extension.sh         # GNOME Shell 扩展语法与清单校验
node --test scripts/slint-release.test.mjs # 发布契约与跨平台脚本测试
python3 -B -m unittest discover -s scripts -p 'test_*.py' -v # OCR 与翻译打包脚本单元测试
cargo tauri dev                            # legacy v0.1.x 热重载开发
cd apps/legacy-tauri/frontend && npx vitest run # legacy 前端 & 共享脚本 Vitest
```

## 架构要点
| 层 | 路径 | 说明 |
|----|------|------|
| Slint 应用 | `apps/slint/` | Slint 1.19.0 原生 UI，v2.0.0 及以上主产品入口 |
| OCR Worker | `apps/ocr-worker/` | 独立 `edition = 2024` workspace；按需动态加载 ONNX Runtime 执行 PP-OCRv6 识别（模型运行时按需下载） |
| Translate Worker | `apps/translate-worker/` | 独立 `edition = 2024` workspace；基于 `ct2rs`（CTranslate2）加载按需下载的 Argos `en↔zh` 模型执行本地离线翻译 |
| 共享领域 | `crates/clippy-core/` | UI 无关模型、配置与业务协议 |
| 平台层 | `crates/clippy-platform/` | 部署身份、兼容旧版数据路径、截图/选区外框/自动粘贴/热键多平台分发与私有文件 |
| 存储层 | `crates/clippy-storage/` | SQLite + FTS5、迁移、真实偏移分页搜索与有界专用工作线程 |
| 媒体/视觉/更新 | `crates/clippy-{capture,media,vision,translate,update,private-files,ocr-protocol}/` | 标注修订、VP9/Opus 录屏回放、图像解码与翻译/验签升级 |
| legacy 维护线 | `apps/legacy-tauri/` | `v0.1.x` Tauri v2 + ES Module/React 冻结维护线（日常 CI 不构建） |
| 快捷键 | X11/Win/macOS: `global-hotkey` / 原生事件; GNOME Wayland: XDG Portal (`ashpd`) |

## 关键约定
- **Slint UI 与多语言契约**：新增或修改 Slint 窗口/控件/文案时，须同步维护 `apps/slint/i18n/zh-CN/LC_MESSAGES/clippy-slint.po` 并通过 `node --test scripts/check-slint-ui-contracts.test.mjs`
- **legacy (`apps/legacy-tauri/`) XSS 防护**：用户纯文本用 `textContent`；富文本 `innerHTML` 仅限
  `scripts/check-html-sinks.mjs` 登记且经 DOMPurify 清洗的渲染点
- **legacy (`apps/legacy-tauri/`) IPC 封装**：业务代码只从 `api.ts` 导入；只有 `scripts/frontend-api-boundary.mjs`
  登记的 `api/*.ts` 领域模块可导入 `@tauri-apps/*` 或直接访问 `window.__TAURI__`
- **语言**：代码注释 / commit 中文，前端 UI 英文
- **构建目标**：Linux x64（deb、AppImage）、Windows x64（NSIS、MSI）、macOS Intel/Apple Silicon（DMG、updater bundle）
- **编码规范**：见项目 Wiki 的「后端编码规范」与「前端编码规范」

## Git Commit 规范

遵循 [Conventional Commits](https://www.conventionalcommits.org/) 格式：

```
<type>(<scope>): <description>

[optional body]
```

### Type（仅限以下 9 种）

| Type | 用途 |
|------|------|
| `feat` | 用户可见的新功能 |
| `fix` | 用户可见的 bug 修复 |
| `docs` | 文档变更 |
| `style` | 代码格式（不改变逻辑） |
| `refactor` | 重构（不改变功能） |
| `perf` | 性能优化 |
| `test` | 测试补充或修正 |
| `chore` | 构建/依赖/工具链维护 |
| `ci` | CI/CD 配置变更 |

### 规则（不可违反）

- **first line 不超过 72 字符**，超出部分放 body
- **"修复"类改动必须用 `fix`**，不用 `feat`
- **版本号只出现在 `release:` type 中**，不在 feat/fix 里夹带 `(vX.Y.Z)`
- **scope 可选但一致**：使用模块名（`storage`、`settings`、`pin`、`ocr`、`search`）
- **body 说明 what/why**，不堆在 first line
- **一个 commit 做一件事**：不要把 CI + release + bugfix 混在同一个 commit

### 示例

```
feat(search): 短输入 LIKE 模糊匹配 + FTS prefix fallback
fix(watcher): select_clip 后 last_hash 更新时序错误
ci: npm install → npm ci + 添加 vite build 检查
release: v0.1.16
```

## 任务闭环规则（不可违反）

变更记录必须与代码实际状态同步：

1. **一个分支做一件事**，分支名反映改动范围，不把无关改动混入同一分支
2. **合入 dev 前必须通过 `./scripts/ci-local.sh`**，跳过的步骤不计为通过。该脚本只验证当前宿主平台，
   Windows / macOS 的条件编译代码不在本机编译图内；发布前须确认 `Check (ubuntu-22.04)`、
   `Native Check (windows-latest)`、`Native Check (macos-latest)` 在**同一个 SHA** 上均为 success
3. **用户可见的变更必须写入 `CHANGELOG.md`**，并写清未验证的边界
4. **新功能先写清 Goal / Requirements / Acceptance Criteria / Out of Scope**，
   再动代码；需求必须有稳定的 GitHub issue、Wiki 页面或仓库文档 ID，PR 和用户可见 CHANGELOG
   引用同一 ID；验收项必须在代码或测试中有对应体现
5. **未完成项一律保留**，不写成全部完成；平台矩阵与安装包构建不计入测试通过数
6. **验证证据分层记录**：本地完整门禁、可选交叉检查、同一 SHA 原生 CI、Native/人工 QA
   不能互相替代；跳过项不计为通过

## 磁盘与构建产物约束（不可违反）

为避免本地 `/home`（worktree / Docker）与 `/mnt/app-disk`（`target/`）被构建缓存写满：

1. **禁止跨工作树长期保留重复 `target/`**：`git worktree` 或多 Agent `share` 工作树合入后须立即销毁并清理其独立缓存
2. **临时测试容器即用即毁**：运行隔离 X11/Wayland/KWin QA Docker 容器优先使用 `docker run --rm`；任务结束须立即清理已退出的 `clippy-*` 容器与临时 fixture 镜像
3. **约束调试符号与及时清理增量缓存**：保持根目录 `Cargo.toml` 的 `[profile.dev] debug = "line-tables-only"`；当宿主分区剩余空间低于 `20 GB` 或完成阶段验证闭环时，及时清理过期 `target/debug/incremental` 与历史 `target/test-artifacts/`
4. **严禁误删持久依赖与用户数据**：不得擅自删除 `~/.cargo` 离线包缓存、用户运行数据目录（`~/.local/share/com.clippy.app/`）及非 Clippy 的 Docker 容器或镜像

## 功能开发流程

详见 [docs/feature-lifecycle.md](docs/feature-lifecycle.md)。核心流程：

```
create task → PRD → 实现 → ci-local.sh → 更新 spec → 更新 CHANGELOG → archive
```
