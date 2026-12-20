# Changelog

## [Unreleased]

关联审查修复蓝图：基于 `dev` @ `af6a1db2`（`v2.0.2`）执行全仓安全、稳定性与 CI/文档加固（Wave 1+2）。

### 破坏性变更与安全加固

- **`cf-translate` 网关升级为 Bearer-only `/v1` 鉴权（破坏性变更）**：
  - 规范端点统一为 `https://<host>/v1` + 严格 `Authorization: Bearer <token>` 请求头；旧路径令牌 URL（`/s/<token>/...`）统一返回 **`410 Gone`**（`path_token_deprecated`）。用户需将自定义端点更新为 `/v1` 并将令牌填入系统钥匙串 API Key；`apps/slint` 启动与设置保存支持将旧 `/s/<token>/v1` 自动拆分为 `/v1` 并迁入钥匙串（失败不丢弃配置，展示脱敏）。
  - 封堵 3 条 `API_KEY` 绕过链（配置 `API_KEY` 时 `GET /` 不调 DO `/init` 不回显令牌、`POST /rotate` 返回 `403 rotation_disabled`、`verifyPresentedToken` 不 fall through 到 DO），DO 未初始化 `/rotate` fail-closed 返回 `409 not_initialized` 且附 `Cache-Control: no-store`。
  - 默认关闭 `observability.enabled`、`ALLOW_ANY_CF_MODEL`（默认 `"false"`）与 `CACHE_TTL_SECONDS`（默认 `0`，显式开启时按 `sha256Hex(token)` 隔离并附 `Cache-Control: private`）；`image_url` 仅放行 `data:image/(png|jpeg|webp);base64`、`msg.role` 校验枚举、CORS 仅精确匹配 `ALLOWED_ORIGIN`、`GET /` 增随机 nonce CSP（去内联 `onclick`）及 `no-store`/`no-referrer`/`X-Frame-Options: DENY`/`nosniff`、502 错误脱敏；同步更新 `benchmark-models.mjs`/`benchmark-formula.mjs` 与 `README.md`。
- **GNOME Shell 扩展协议升级至 v10（无密 `ShellHelperReady`）**：
  - `extension.js`、`metadata.json` 与 `crates/clippy-platform/src/gnome_extension.rs` 同步升级至 **v10**；`enable()` 改为无参 `ShellHelperReady` 通知并配合 500ms claim 防抖（不再通过 D-Bus 广播明文 token）；`CaptureAreaAsync` 增加 `Number.isFinite(scale)`、`scale <= 8` 与 64M 像素上限并改用 `write_bytes_async`；`_readToken()` 按 mtime 缓存。旧版冻结维护线 `apps/legacy-tauri/native/src/capture/shell_extension.rs` 维持 v7 不变。
- **Release 正式构建禁用外部覆盖环境变量**：
  - `clippy-vision`（`CLIPPY_OCR_MANIFEST`、`CLIPPY_TESSERACT_PATH` 及未签名 Python manifest）与 `clippy-translate`（`CLIPPY_TRANSLATE_WORKER_PATH`）仅在 `debug_assertions` 或 `DistributionChannel::Qa` 模式下通过 `set_allow_dev_env_overrides(true)` 开放，正式 Release 默认禁用并清理相关设置页/缺失提示文案。
- **供应链、敏感数据隔离与 FFI/私有文件加固**：
  - `clippy-translate/src/models.rs` 对非回环下载强制 `.https_only(true)`（回环保留独立 agent 兼容测试），`import_translate_model_zip` 解压前强制校验 SHA-256，`verify_expected_pair_metadata` 对缺失/空元数据 fail-closed，`download_ocr_models_with_pins` 切换前复验 staging 哈希并用备份守卫防中断损坏。
  - `clippy-core/src/clipboard.rs` 分隔符剔除 `/` 并新增 `is_clippy_secret_token`（精确匹配 `clippy_` + ≥16 位 ASCII hex，避免误伤 `clippy_storage`/`clippy_core`）；`clippy-storage` 启用 `PRAGMA secure_delete = ON`，`set_ocr_text` 事务内复检敏感标记（只升不降）并同步/排除 FTS5（`search_v4_ocr_no_sensitive`）。
  - `clippy-private-files` Unix 打开路径接入 `O_NOFOLLOW` 并拒绝 symlink，`write_private` 改为同目录 PID+原子计数临时文件原子替换（保留 `write_private_with_permissions` 失败保护契约）。
  - `clippy-media`（`pulse.rs`、`system_cpal.rs`、`windows_audio.rs`）、`clippy-platform`（`windows_events.rs`、`capture/macos.rs`、`instance/macos.rs`）、`vendor/webm/src/lib/mux/writer.rs` 与 `vendor/xcap/src/windows/wgc_frame_slot.rs`（同步更新 `PATCHES.md` 与 `verify-xcap-patch.mjs` 摘要）统一补齐 FFI `catch_unwind`、空指针/边界/对齐校验与 poison-safe 锁。

### 稳定性、资源与体验修复

- **核心与存储**：修复 `codec.rs` UTF-8 切片越界、`html_decode`/`\u{...}` $O(n^2)$ 扫描及 `i64::MIN`/`-i128::MIN` 溢出与双符号解析；`archive_format.rs` 内部改用 `Arc<[u8]>` + 512 MiB 展开预算 + 渲染/`validate_png` 记忆化并封顶读取预分配；`latex_preview.rs` 限制 token/网格行列上限；`formula.rs` 先缩放到 1600px 并改线性 `strip_tag_block`；`table_grid.rs` 增递归深度上限 `16`；`native.rs` 文件探测移入 `spawn_blocking` 并消除锁 `.expect()`；`clippy-storage` 接入 `gc_orphan_image_data` 清理孤儿图片资产/修订、`pin_workspace.rs` 改用 `octet_length` UTF-8 字节预算、搜索与计数统一纯 ASCII FTS-first / 其余及无命中 LIKE-fallback 路由并钳位 `offset`/`limit`。
- **平台、媒体与独立 Worker**：`manifest.rs` 完善崩溃残留（孤儿 `segment-*` / `*.partial` / `.manifest-recovery-*.tmp`）白名单清理并移除删除前全量 SHA-256 校验（保留 symlink/未知文件/活动会话拒删不变量），`MAX_SESSIONS = 128` 先过滤有效目录；`pulse.rs` 支持超队列分块写入与延迟查询失败降级；`linux_audio.rs` 超时主动发送停止信号；`webm_remux.rs` 在 `CLUSTER` 前校验头部状态；`pipewire_frame.rs` 严格边界与 checked 算术；`deb.rs` PackageKit 安装增 300s 超时；`windows/handoff.rs` 清理超 24h 孤儿暂存目录；`local_offline.rs` 拆分 `WORKER` 锁边界避免 `shutdown_worker()` 被阻塞并增 500ms grace 轮询；`apps/translate-worker` stdin 改为有界通道+限长读取且限制 `batch <= 512`。
- **Slint 应用层**（按修复蓝图 `fix-slint-app` 同期落地，以独立合并验收为准）：`gnome_helper::request` 去同步回流 `invoke_*` 修复 `BorrowMutError`；收窄 `NonActivating` 守卫不跨 `.await`；长截图增代次守卫与 `open_viewer` 失败干净收尾；`Editor` 允许忙态 `Action::Close`；修复 4 处 `.spawn(...).ok()` 永锁 `busy`；`start_smart_redact` 补回滚与取消令牌；`tools.rs`/`tools.slint` 修复 `Ctrl+Enter` 云端重译路由；`pins.rs` 补窗口实例代次校验与清理。

### 构建、CI 与文档

- 根 `Cargo.toml` 为 `[profile.release]` 增加 `brotli` 与 `brotli-decompressor` `opt-level = 3`。
- `scripts/check-gnome-extension.sh` 注释修正指向 `crates/clippy-platform/src/gnome_extension.rs` 与现行单测名，并从 `ci-local.sh` legacy 段移入默认 `run_slint_segment()`、接入 `.github/workflows/build.yml` Linux 检查。
- `.github/workflows/build.yml` 新增 `apps/legacy-tauri/native/vendor/xcap/Cargo.lock` 依赖审计与 `linux-release`（`Skia Software`）X11 桌面回归步（`ci-local.sh` 支持 `CLIPPY_TEST_SKIA=1` 或 `SLINT_SKIA_CACHE` 触发）。
- 修复 `apps/legacy-tauri/frontend/tests/rust-audit-workflow.test.js` 对齐固定 `cargo-audit-x86_64-unknown-linux-musl-v0.22.2` 二进制与 SHA-256，重新接入 `build.yml` 与 `ci-local.sh` 默认 Vitest 列表。
- 移除 `.github/dependabot.yml` 中无 `package-lock.json` 的 `/workers/cf-translate` 虚挂条目；同步修复 `apps/slint/README.md`（版本号 `v2.0.2`、移除失效 `--runtime-only`、补全 `prepare-slint-appimage-runtime.sh` 目录参数与 `inject-deb-postrm.sh`）、`docs/architecture.md`（GNOME v10/v7 区分、工具数、Bearer-only 与 Release 环境变量门控）、`docs/CI.md`、`docs/windows-development.md` 与 `CONTRIBUTING.md`。

### 跨平台与验证说明

- **Linux `x86_64` 已验证**：
  - Stage B1：`workers/cf-translate` `worker.test.mjs`（16/16）、`benchmark-*.mjs` 语法、`check-gnome-extension.sh`、`clippy-translate`（clippy + 62 passed）、`apps/translate-worker`（clippy + 8 passed）、`verify-xcap-patch.mjs`、`clippy-core`/`clippy-capture`/`clippy-vision`（29/116/97 passed）与 `clippy-storage`（69 passed；2 例 `0o600` 权限测试在沙箱 `fuseblk` `TMPDIR` 下呈 `0o755`，需 POSIX `TMPDIR` 复验）、`clippy-platform`/`clippy-media`/`clippy-private-files`/`clippy-update`（POSIX btrfs `TMPDIR` 下 79/264/8/16 passed，Linux 媒体全 feature 417 passed / 2 ignored）。
  - Stage B2（`fix-ci-docs`）：`./scripts/check-gnome-extension.sh`（exit 0）、`node --test scripts/slint-release.test.mjs`（18/18）、6 项共享 Vitest 套件（含 `rust-audit-workflow.test.js`，71 passed / 9 skipped）、`bash -n scripts/ci-local.sh scripts/check-gnome-extension.sh`（exit 0）。
  - `fix-slint-app` 与整仓最终 `./scripts/ci-local.sh` 需在 Stage B2 并行轨完成后独立复验。
- **尚未验证边界（待同 SHA 原生 CI 与真机复验）**：
  - 以下 **6 处跨平台条件代码**不在 Linux `x86_64` 编译图内，尚未经同 SHA `Native Check (windows-latest)` / `Native Check (macos-latest)` 编译与测试验证：
    1. `crates/clippy-media/src/recording/platform/windows_audio.rs`
    2. `crates/clippy-platform/src/windows_events.rs`
    3. `crates/clippy-platform/src/capture/macos.rs`
    4. `crates/clippy-platform/src/instance/macos.rs`
    5. `crates/clippy-update/src/windows/handoff.rs`
    6. `apps/legacy-tauri/native/vendor/xcap/src/windows/wgc_frame_slot.rs`
  - GNOME Shell 扩展 **v10** 更新需用户注销并重新登录 GNOME 会话后完整生效；`apps/translate-worker` 加载期单文件 SHA-256 仍待补充独立 pin 与依赖（目前仅下载/导入 ZIP 强校验 SHA-256）。

## v2.0.2

关联设计规格：[docs/superpowers/specs/2026-12-15-capture-pin-vision-redesign.md](docs/superpowers/specs/2026-12-15-capture-pin-vision-redesign.md)

### 核心亮点

- **截屏工具栏收敛、命名统一与样式/圆角去色边升级（A1）**：重构 `CaptureWindow` 为单行极简工具栏（`548px`）+ 按需展开情境子栏（历史 `撤销 / 重做` 从右锚点向左伸展保持核心图标零抖动）；取消选区右上角独立悬空圆钮，将 `圆角 / 水印 / 自动吸附` 统一整合进工具栏 `Style & options` 融合浮窗；识别与公式菜单及弹窗按钮精简统一为 **`OCR` / `QR` / `LaTeX`**（同步锁定简体中文文案为 `OCR`）；三端画笔统一采用连续可拖拽粗细滑条与 `px` 实时读数（移除 `S / M / L` 离散预设），水印默认文本留空且默认关闭日期，并在效果计算期间以 `effect-pending` 冻结冲突交互；从截屏与三端编辑工具栏移除序号 (`①`) 按钮与重置子条（后端仍保留 `Annotation::Step` 渲染与历史修订解码兼容）；升级 [corner_detect.rs](crates/clippy-capture/src/corner_detect.rs) 为 `38×38` 2D L 型像素弧拟合（支持 `R0..R32`、1px 窗框边线与视觉吸附子选区），并在 [capture.rs](apps/slint/src/app/capture.rs) 静图输出前对带圆角抓屏执行 `decontaminate_window_corners`（保留 PNG Alpha 透明通道，消除桌面合成遗留杂色边）。
- **贴图净图区、纯等比满屏缩放、原位贴图与拆离式无抖动编辑（A2）**：
  - **净图区与截图级顶栏对齐**：移除 `PinnedWindow` 常驻右竖条与内部 `2px` 边框内缩，闲置态呈现无外框 1:1 圆角卡片（`snap-fill` 像素对齐防模糊），鼠标悬停顶部展示 `#1c1d22f0` 深色毛玻璃顶栏（`38px`，窄窗 `<188px` 自动切为 `34px`）及可滚动 `⋯` / 右键菜单；
  - **方案 A 纯等比桌面满屏缩放**：移除二级内部裁切缩放与平移状态，支持 `10%` 至桌面工作区可用上限（预留 `64px / 96px` 顶栏与 Dock 安全边距）的无级指数滚轮/触控板纯等比扩张（运行时最高 `2400%`，`>= 400%` 启用邻近像素锐化，SQLite 维持 `0.25..=4.0` 持久化零迁移兼容），监听 `ScaleFactorChanged` 并按物理像素差分触发 `Action::SyncScale`；
  - **原位原大小全链路闭环**：单屏/跨屏直接贴图及基于 RGBA 像素指纹 `PinOriginRegistry`（容量 16）的 `Capture → Copy → Ctrl+F10 PinLatest / 历史或启动器 Pin` 均按原选区左上角 1:1 逻辑尺寸原位弹出并持久化 `placement`（近右/底边时自动钳位并由 `image_offset_x` 补齐坐标）；将 GNOME Shell 扩展升级至 **v9**（[extension.js](gnome-extension/clippy-windows@clippy.local/extension.js)），新增 `PrepareWindowPlacement`（在 `window-created` / `notify::title` 提前消费并跳过默认映射动画）与 `GetWindows` 矩形查询；
  - **拆离式无边框顶置编辑栏与调色面板**：`PinnedWindow` 切换「编辑 ✎ / 完成」或展开外观调节不再改变自身窗口尺寸与位置，改为打开独立无边框窗口 [PinEditBarWindow](apps/slint/ui/pins.slint)（`536×78`）与 [PinAdjustmentsWindow](apps/slint/ui/pins.slint)（`312×212` / 水印展开 `278`），同步 `above` 置顶状态、键盘焦点与自动贴边/跨屏定位，配合 `Action::EnsureEditBar` 延迟补建与 `X11/Windows/macOS` / `GNOME Wayland` 原生驱动（保留非 GNOME Wayland 窗内 `84px` / `edit-dock-overlay` 浮动底栏兜底）；彻底消除 Wayland 分数缩放 + Mesa EGL (`wl_egl_window_resize` / `wp_viewport`) 首帧 1 帧拉伸/压扁闪变与窄图撑宽；
  - **三端统一标注与无闪烁防丢帧渲染**：[UnifiedAnnotationBar](apps/slint/ui/canvas-tools.slint)（17 项界面工具）与 [CanvasAdjustmentsPopover](apps/slint/ui/canvas-tools.slint) 统一深色毛玻璃双行交互、`120 ms` 延迟显示忙态、`EditorRenderSlow` 独立 `rendering` 状态锁与快速参数调节合并队列（`pending_adjustments`），兼顾原位点击文字与可选胶囊底色。
- **跨平台核心引擎与 OCR / 表格 / 公式 LaTeX 链路升级**：
  - 在 `clippy-capture` 新增 `DocumentWatermark`（`Off / Corner / Tiled` + 日期 + 透明度，空文本+无日期零输出）、纯像素视觉子区域吸附（`Tab` 内外层级切换）及本地 OCR 敏感信息 `Smart redact`（精确识别 JSON 引号键值、过滤年份区间、按代次/退窗清理句柄）；
  - 新增像素级视觉表格网格引擎 [table_grid.rs](crates/clippy-vision/src/table_grid.rs)，重做 [layout_rules.rs](crates/clippy-vision/src/layout_rules.rs) 多行折行/3+ 列表与排序比较器严格全序（修复密集 OCR 框触发 `smallsort` panic），并在 [table_recovery.rs](crates/clippy-vision/src/table_recovery.rs) 串联空白格检墨补识；
  - 重构 `ImageTextWindow` 为淡化画布框线 + 右侧 `Text / Table / Translation` 分页工作区与 `Copy Markdown / TSV` 导出；升级 Cloudflare 网关 `workers/cf-translate`（`image_url` 透传、4 MiB 多模态支持、视觉降级链及 `npm run bench:formula`）、`clippy-vision` 公式深底反色/`Lanczos3` 预处理及 [latex_preview.rs](crates/clippy-capture/src/latex_preview.rs) 离线矢量渲染与 `FormulaWindow`（自适应 `Stacked / Split` 与 `75%–160%` 逻辑像素缩放）。

### 跨平台与验证说明

- **Linux `x86_64` 已验证**：
  - 全量本地门禁 `CLIPPY_SLINT_QA_ARTIFACTS=target/test-artifacts TMPDIR=/tmp ./scripts/ci-local.sh` **24 通过，0 失败，0 跳过**（覆盖共享 crates、Slint `clippy -D warnings`、单元/集成测试、`.po` 与 UI 契约 `REG-01` ~ `REG-07`、Workers 单测、发布契约与 Xvfb 无头 X11 全套回归含 `PinEditBarWindow` / `PinAdjustmentsWindow` / `PinLatest` 原位回归）；
  - GNOME Shell 扩展静态语法与清单校验 `./scripts/check-gnome-extension.sh` 通过（单独执行，默认 `ci-local.sh` current 段未包含该脚本），且已于本机 GNOME Wayland 会话完成贴图缩放、原位贴图与切换编辑视觉实机验证。
- **尚未验证边界**：
  - `Windows`（`windows-latest`）与 `macOS`（`macos-latest`）条件编译及拆离式 `PinEditBarWindow` / `PinAdjustmentsWindow` 跨屏跟随、混合 DPI `SyncScale` 与原位恢复尚未在本机验证，需后续推送后由 GitHub Actions 同 SHA 多平台 CI 矩阵与真机完成复验；
  - 非 GNOME Wayland（如 KDE KWin / Sway）窗内 `84px` / `edit-dock-overlay` 回退路径未在本机自动化运行；GNOME Shell 扩展 v9 更新需用户注销重新登录 GNOME 会话后完整生效（重登前安全回退 v8 `PlaceWindow`）。

## v2.0.1

### 核心亮点

- **桌面穿透全向手动长截图（`LS-PASSTHROUGH-01`）**：彻底废除阻挡桌面的 `400×560` `LongshotWindow` 模态框并移除全部自动滚轮注入；选区进入长截图后立即释放遮罩与焦点，以零 Slint 外侧 2px 视觉边框（X11 / Windows / GNOME Shell v8）与 `NonActivating` 防入镜悬浮条将鼠标滚轮、触控板、滚动条和键盘控制权完整交还桌面，支持任意上下左右与 2D 回环自由滚动拼接，依托 Diff ROI + `O(N log N)` 1D 梯度投影 ZNCC + 2D 高通相位相关 + 掩码分桶精排，解决固定侧栏/高留白下的水平与双向滚动配准难题。
- **`runtime-only` 模型解耦与安装包减负（~183 MB）**：移除闭源 EdgeGNN 分支及约 38 MB 预置 PP-OCRv6 权重，安装包仅保留轻量 `clippy-ocr-worker`（ONNX Runtime CPU）与 `clippy-translate-worker`（CTranslate2）运行时；OCR 与离线翻译模型改为按需流式下载、校验锁定 SHA-256，并在 `.deb`/MSI/NSIS 覆盖升级时保留、彻底卸载时自动清理。
- **CTranslate2 离线 + Cloudflare Workers AI 零配置双引擎翻译**：精简 5 个旧翻译接口并保留 CTranslate2 离线（Argos `en↔zh`）与 OpenAI-compatible（含零配置 Cloudflare Workers AI SQLite DO 一次性随机链接网关）；双引擎启用时严格默认离线优先并支持一键云端精译与中英混排技术词分段保真。
- **Slint 原生 Markdown 富预览与工具栏方案 B 重构**：剪贴板侧边栏与设置页更新日志升级统一 `RichDocumentView`（`H1–H6`、GitHub Alerts、任务列表、代码块一键复制、21 类结构化卡片与 `Source / Preview` 切换）；截图与贴图工具栏统一升级为「方案 B」高辨识度语义图标并在贴图侧栏直达 OCR。
- **OS 级隐藏剪贴板与 `search_v3_no_sensitive` FTS5 隐私隔离**：端到端识别 Linux Wayland / Windows / macOS 密码管理器隐藏标记，将 `clips_fts` 迁移为严格过滤 `is_sensitive = 1` 的独立 FTS5 虚表，并修复多窗焦点、MSI 升级路径与音频/OCR 并发边界。

### 桌面穿透全向长截图重构

- **交互重构与控制权归还**（[2026-12-08-longshot-desktop-passthrough.md](docs/superpowers/specs/2026-12-08-longshot-desktop-passthrough.md)、[architecture.md](docs/architecture.md)）：
  - 废除阻挡桌面的独立长截图窗口，选区进入长截图后立刻释放遮罩与焦点，归还鼠标滚轮、触控板、滚动条与键盘操作给底层桌面应用。
  - 彻底移除 v2.0 自动滚轮注入模块（`clippy_platform::scroll`、`wayland_scroll` 与 `longshot::automatic`）及相关 UI / 托盘入口，滚动全程由用户自由操作，并补全 [clippy-slint.po](apps/slint/i18n/zh-CN/LC_MESSAGES/clippy-slint.po) 词条。
- **任意上下左右 / 2D 全向拼接引擎与内存治理**（`crates/clippy-capture/src/longshot/`、`apps/slint/src/app/longshot/worker.rs`）：
  - 新增四阶段 `LongshotStreamTracker`：Stage 1 极速差分过滤闪烁光标 → Stage 2 基于 [`registration.rs`](crates/clippy-capture/src/longshot/registration.rs) 的缓存 `LumaPlane` + 紧凑 `DiffRoi` 隔离固定边栏与高留白背景 + `O(N log N)` 1D 方向梯度投影 `|∂I/∂x|`/`|∂I/∂y|` 窗口化 ZNCC 峰值提取 + 2D 高通相位相关全向初搜 + 仅针对 `D(p) || D(q)` 有效变化像素的掩码分桶截尾精排与 `±4px` 副轴微偏精修（根治真实桌面 UI 水平滚动时因 `dy=0` 误覆盖及固定左栏/大留白导致的左右识别失效）→ Stage 3 封顶 `commit_min <= 120` 停稳尾帧补齐、防误清 `pending_tail` 及结束 `flush_pending` 立即落盘 → Stage 3.5 受回访及纵横双轴静止比例共同保护的原地懒加载刷新。
  - 支持 `TrackingLost` 后精确回停零位移恢复与近期/原点检查点池（最多 6 个锚点）快速自愈。
  - 纵/横双轴独立固定边缘检测 + **邻域感知多片区中点接缝合成**（支持任意 90° 转向、2D 回环及越过原点回滚时的固定顶底/左右栏防重影与零空洞保证）、单/多轴安全窗口外历史条带渐进压缩，以及跟随当前活跃二维视口坐标的 O(1) 有界预览 `preview_viewport_pixels`（保持横向宽图可读比例）。
- **零 Slint 原生边框与防入镜悬浮条**（`crates/clippy-platform/`、`gnome-extension/`、`apps/slint/`）：
  - 在 X11（`x11rb override_redirect`）、Windows（无阴影 `WS_POPUP | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT` + `WDA_EXCLUDEFROMCAPTURE`）与 GNOME Wayland（扩展 D-Bus v8 `ShowCaptureBorder` / `HideCaptureBorder` `St.Widget`）实现选区外侧 2px 纯视觉边框。
  - 实现 `NonActivating` Winit 窗口属性钩子与 X11 `UTILITY`/`_NET_WM_USER_TIME=0` 属性配置，提供 `LongshotHudWindow`（`400×48` 紧凑栏）与 `LongshotPreviewWindow`（`168×480`），在全屏或无安全空间场景降级为系统托盘及再按截图快捷键收尾。

### 离线 OCR 解耦、智能版面与识字窗交互升级

- **移除 EdgeGNN 并解耦 PP-OCRv6 离线模型包**：
  - 删除私有闭源 EdgeGNN 排版分支、`edge_labels` / `edge_warning` 协议字段及设置页清单入口；修正 `models_cache_tag()`（[enhanced.rs](crates/clippy-vision/src/enhanced.rs)、[native.rs](crates/clippy-vision/src/native.rs)）改用 `bundle::model_pins()` 全量 5 个模型文件元数据摘要。
  - 安装包不再预置约 38 MB 的 PP-OCRv6 模型文件（仅保留 `clippy-ocr-worker` 与 ONNX Runtime CPU 运行库）；`prepare-slint-ocr.py` 与 `.github/actions/slint-ocr-bundle` 默认切换为 `runtime-only`，仅 Ubuntu `build.yml` 保留按需 `--with-models` 真模型回归；离线 OCR 模型改为按需流式下载、校验 SHA-256 并存放于固定用户模型目录（`~/.local/share/<app-id>/models/ocr`、`%APPDATA%\<app-id>\models\ocr`、`~/Library/Application Support/<app-id>/models/ocr`）。
- **OCR 智能段落/表格版面重建**（[layout_rules.rs](crates/clippy-vision/src/layout_rules.rs)、[规则文档](docs/ocr-layout-rules.md)）：
  - 替换原生 `native_layout` 对单框碎片的拆分策略，按默认空间顺序（从左到右、从上到下）排序，并基于中位行高动态容错 `px` 级微抖动（`y_jitter`/`x_jitter`）；支持同行空格/引号/标点拆框合并、自然折行段落合并（英文软连字符回接与中文无多余空格衔接）、大间距/等列对齐网格自动渲染为 GFM Markdown 表格（同时保护双栏散文不误判成表）、无序/有序列表悬挂续行合并、代码块缩进还原、堆叠键值对保留及混合页表格子切片。
- **识字窗 `Ctrl/Cmd` 多选与拖拉框选**（`apps/slint/ui/vision.slint`、`apps/slint/src/app/vision.rs`）：
  - 支持鼠标左键拖拉实时矩形框选合并/生成表格，以及 `Ctrl/Cmd + 点击` 在原图框与右侧段落卡片上按点击序号（`1, 2, 3...`）累加多选（邻接点击自动智能合并）、一键「自动排版」回空间顺序、`Ctrl+A` 全选及 `Esc` 逐级取消，并直接接入底部编辑框、复制与双引擎翻译链路。

### CTranslate2 离线 + OpenAI 兼容双引擎与零配置 Cloudflare 网关

- **精简翻译引擎并新增独立离线翻译运行时**：
  - 删除 `libretranslate`、`deepl`、`google`、`bing`、`youdao` 翻译接口与非官方网页抓取回退逻辑；配置文件版本升至 `v3`，自动从 `v1`/`v2` 迁移并保留已配置的 `openai_compatible` 端点与模型；设置保存时纳入 `preferred_languages` 变更判断（[settings.rs](apps/slint/src/app/settings.rs)）。
  - 新增独立 `apps/translate-worker/`（基于 `ct2rs` + `sentencepiece`、`ruy`/`accelerate` 后端，定制 `ArgosTokenizer` 与 60s 空闲自退），以纯二进制形式打包随附，首次使用按需下载并校验 Argos `en-zh` / `zh-en` 模型包到 `<data_dir>/models/translate`。
- **OpenAI 兼容增强、双引擎路由与中英混排保真**：
  - OpenAI-compatible 支持系统钥匙串密钥、Cloudflare 网关 `/s/<token>/v1` 免单独密钥（未手动填模型时默认路由 `gemma4`）及本地回环 HTTP 无密钥直连（如 Ollama）；解析 `clippy_meta.detected_source_language`、支持「Test & Fetch Models」与 6 类情景推荐卡片（`gemma4` / `glm` / `sealion` / `qwen` / `gemma4-deep` / `mistral`），提示词请求超时提升至 `60s` 并清理 `<think>`/`<thought>` 标签。
  - 双引擎同时启用时（剪贴板侧边预览、`Ctrl+Enter`、文本工具箱及识字窗行/段翻译）严格默认优先本地离线 CTranslate2 翻译，界面直达「`Translate`（本地离线）」与「`Online` / `Use Cloud`」双按钮，重译失败保留本地译文并支持直接重试；抽取 `CloudRetranslateMemory`（`apps/slint/src/app/vision.rs`）统一侧栏、工具箱与识字窗行为，并统一使用 `detect_text_language` 让欧语文本正确回退云端（[local_offline.rs](crates/clippy-translate/src/providers/local_offline.rs)、[openai_compatible.rs](crates/clippy-translate/src/providers/openai_compatible.rs)）。
  - 修复中英混排技术笔记语种判定（[direction.rs](crates/clippy-translate/src/direction.rs)、[language.js](workers/cf-translate/src/language.js)）与 CTranslate2 按行及技术 token 分段隔离翻译（[apps/translate-worker/src/main.rs](apps/translate-worker/src/main.rs)），完整保留 Unix 路径、`snake_case`、`CamelCase` 与花括号展开并在英文短语与 `(` 间补充单空格。
- **零配置 Cloudflare Workers AI 翻译网关**（[workers/cf-translate/](workers/cf-translate/README.md)、[handler.js](workers/cf-translate/src/handler.js)、[models.js](workers/cf-translate/src/models.js)）：
  - 基于 Free 方案 SQLite Durable Object 在首次访问时自动生成一次性明文随机连接 URL（重部署保留，支持 `/rotate` 轮换及 `TOKEN_EPOCH` 无损重置），无需在部署向导预先填写密钥或变量。
  - 内置语言自动检测、优先级互转、默认 `gemma4`（`@cf/google/gemma-4-26b-a4b-it` 非思考）+ `glm` 兜底及多模型切换与隔离 Edge Cache（仅 `temperature === 0` 缓存）；加固 `readJsonBody`（`Content-Length` 与流式字节上限）、`messages` / `temperature` `[0, 2]` 校验及外层切片式 `unwrapSourceTextTag`。
- **离线模型管理中心与跨平台升级保留 / 卸载清理**：
  - Slint 设置页新增「Offline Models」管理卡片与 Screenshot 页快速下载入口，支持下载进度、取消、删除、一键清理与 `--clean-models` CLI 参数。
  - Linux `.deb`（注入 `DEBIAN/postrm`）、Windows MSI（WiX `CustomAction`）与 Windows NSIS（定制 `Section Uninstall`）实现覆盖升级保留 `models/`、彻底卸载自动清理 `models/` 而不误删历史数据库与配置；macOS 与 AppImage 提供界面与 `--clean-models` 清理入口。

### 原生 Markdown 富预览、工具栏视觉重构与 Slint UI 打磨

- **统一富文档渲染器与剪贴板/更新日志全功能支持**（[rich-document.slint](apps/slint/ui/rich-document.slint)、[preview_document.rs](apps/slint/src/app/preview_document.rs)、[code.rs](apps/slint/src/app/preview_document/code.rs)、[classify.rs](apps/slint/src/app/preview_document/classify.rs)、[history-preview.slint](apps/slint/ui/history-preview.slint)、[preview.rs](apps/slint/src/app/preview.rs)、[update.rs](apps/slint/src/app/update.rs)）：
  - `RichDocumentView` 新增标题层级（`H1–H6`）、引用与 GitHub Alerts、有序/无序多级列表与任务列表（`☑`/`☐`）、删除线、分隔线、代码块语言角标与一键复制、键值对卡片与色卡容器，配置 32 条文档级 LRU 缓存与嵌套深度/块数上限；`ProseBlockText` 支持整段 `Ctrl+A` → `Ctrl+C` 复制并保持代码块/表格单元格独立选区复制；修复长链接与 `kv-card` 向右溢出并移除译文 `110px` 高度截断。
  - 侧边栏接入无围栏 Markdown 评分识别（防 Python/Shell/YAML `#` 误判）、20+ 语言高亮与 `32 KiB` 防抖采样、21 类开发与日常结构化卡片、带 HTML 外壳智能识别及顶栏 `Source / Preview` 即时切换；设置页更新日志移除 `1600` 字符截断并安全放行 `https://` 发布外链。
- **截图与贴图工具栏方案 B 图标重构与贴图侧栏 OCR**（[canvas-tools.slint](apps/slint/ui/canvas-tools.slint)、[capture.slint](apps/slint/ui/capture.slint)、[pins.slint](apps/slint/ui/pins.slint)、[pins.rs](apps/slint/src/app/pins.rs)）：
  - 将 `CanvasIcons` 升级为「方案 B · 截图直觉」风格并收口通用动作图标，消除画笔/荧光笔/高亮/取色等图标撞脸及选区/长截图/马赛克/透明度/工作区/聚光灯语义模糊，确保主工具栏与多屏快捷栏均含 `Scan code` / `Recognize text`；在贴图悬浮侧栏为图片贴图补齐直接可见的 `Recognize text` 按钮并扩展侧栏/窗口最小高度（`357→387px`、`383→413px`）与 `ocr_enabled` 实时同步。
- **窗口焦点、快捷键、OCR 门控、窄屏重排与 i18n 补全**（[capture.slint](apps/slint/ui/capture.slint)、[viewer.slint](apps/slint/ui/viewer.slint)、[editor.slint](apps/slint/ui/editor.slint)、[vision.slint](apps/slint/ui/vision.slint)、[recording.slint](apps/slint/ui/recording.slint)、[workspace.slint](apps/slint/ui/workspace.slint)、[tools.slint](apps/slint/ui/tools.slint)、[codec.slint](apps/slint/ui/codec.slint)、[settings.slint](apps/slint/ui/settings.slint)、[app-window.slint](apps/slint/ui/app-window.slint)）：
  - 重构 `CaptureWindow` `FocusScope` 层级防止扫码弹窗吞键并修复 `Esc` 优先关闭弹窗；为 `EditorWindow`/`ViewerPane` 补齐全局快捷键与 `!root.busy` 并发保护；为 `ImageTextWindow`、`RecordingLibrary`、`WorkspaceWindow`、`ToolsWindow` 补全 `forward-focus`；在 `EditorWindow`/`LauncherWindow` 实时同步 `ocr_enabled` 门控；恢复主面板可关闭 `StatusBanner`。
  - 修复设置页、查看器浮动条、识字窗窄栏、编解码窗/文本工具箱 `char-wrap`、录屏库及贴图卡片窄屏裁切溢出；补全多模块 `tr()`/`message()` 包装与 [clippy-slint.po](apps/slint/i18n/zh-CN/LC_MESSAGES/clippy-slint.po) 词条，并在语言切换时同步刷新已打开的编解码窗与文本工具窗。

### 安全、隐私隔离、稳定性与工程门禁

- **高危安全与敏感隐私端到端隔离**：
  - 删除误入仓库的无关第三方脚本根目录 `install.sh`。
  - 剥离 Windows `fs::canonicalize` 产生的 `\\?\` verbatim 前缀以修复 `msiexec` 静默升级失败（[clippy-update/src/lib.rs](crates/clippy-update/src/lib.rs)、[windows.rs](crates/clippy-update/src/windows.rs)、[handoff.rs](crates/clippy-update/src/windows/handoff.rs)）。
  - 识别 Linux Wayland (`x-kde-passwordManagerHint`)、Windows (`ExcludeClipboardContentFromMonitorProcessing`) 与 macOS（`org.nspasteboard.ConcealedType` / `TransientType` / `com.agilebits.onepassword`）密码管理器隐藏标记（[clipboard.rs](crates/clippy-platform/src/clipboard.rs)、[portal/clipboard.rs](crates/clippy-platform/src/paste/portal/clipboard.rs)）；将 `Content::Html` 纳入敏感检测、禁止通过历史 ID 将敏感图片置入编辑/贴图预览绕过保护（[apps/slint/src/app/clipboard.rs](apps/slint/src/app/clipboard.rs)、[pins.rs](apps/slint/src/app/pins.rs)）；将 `clips_fts` 迁移为独立 FTS5 虚表（`search_v3_no_sensitive`）并在检索与统计中严格过滤 `is_sensitive = 1`（[clippy-storage](crates/clippy-storage/src/lib.rs)）。
- **跨平台运行时与维护线稳定性修复**：
  - `clippy-translate-worker` stdout 读取增加 30 秒超时与异常重启；移除 MP3 解码路径 `expect`/`unreachable`/索引与减法 panic（[speech.rs](crates/clippy-media/src/speech.rs)）；OCR 单飞队列补齐 RAII panic 清理护栏与 poison-safe 锁（[runtime.rs](crates/clippy-vision/src/runtime.rs)）。
  - macOS `AudioStream` 改用 poison-safe 锁及 `Drop` 流输出清理（[audio.rs](crates/clippy-platform/src/capture/macos/audio.rs)）；Windows 外部进程启动附加 `CREATE_NO_WINDOW`；修复冻结维护线 `apps/legacy-tauri/native` 编译漂移及 [release.yml](.github/workflows/release.yml) `runtime-only` 说明。
- **防回归工程体系与文档视觉全面焕新**：
  - 新增标准回归目录 [docs/regression-catalog.md](docs/regression-catalog.md)（`REG-01`~`REG-06`）、跨端黄金语料 [translate-direction-corpus.json](tests/fixtures/translate-direction-corpus.json) / [preview-edge-cases.json](tests/fixtures/preview-edge-cases.json) 与零桌面依赖静态契约测试 [check-slint-ui-contracts.test.mjs](scripts/check-slint-ui-contracts.test.mjs)（`StyledText` 防溢出、双按钮接线、图标去重及 `.po` 100% 翻译覆盖），统一接入 [ci-local.sh](scripts/ci-local.sh)、[ci-windows.ps1](scripts/ci-windows.ps1)、[build.yml](.github/workflows/build.yml)、[slint-release.mjs](scripts/slint-release.mjs)、[verify-slint-ocr-pe.mjs](scripts/verify-slint-ocr-pe.mjs) 与 [verify-slint-ocr-msi.ps1](scripts/verify-slint-ocr-msi.ps1)。
  - 全面重构 [README.md](README.md) 与 [docs/README.zh-CN.md](docs/README.zh-CN.md) 为「开发者全能手册风」，更新顶部 Banner（[banner.png](docs/banner.png)）与 7 张真实 `v2.0` Slint 原生界面实拍图，并同步 [CLAUDE.md](CLAUDE.md)、[AGENTS.md](AGENTS.md)、[CI.md](docs/CI.md)、[windows-development.md](docs/windows-development.md)、[native-qa.md](docs/native-qa.md) 与 [feature-lifecycle.md](docs/feature-lifecycle.md) 为 `runtime-only` 架构说明。

### 验证覆盖与已知边界

- **本机 Linux x86_64 已实测通过**：
  - 完整 `TMPDIR=/tmp ./scripts/ci-local.sh`（格式检查、`cargo clippy -- -D warnings`、工作区单元测试含 **53 项**长截图全向与真实桌面 UI 横向夹具回归、`apps/ocr-worker` / `apps/translate-worker`、`check-slint-ui-contracts.test.mjs`、`slint-release.test.mjs`、`workers/cf-translate` 单测、共享脚本 Vitest，以及 Xvfb 无头 X11 全四方向+同会话任意下/右/上/左 2D 手动滚轮穿透拼接 + 顶底栏零重影 + `TrackingLost` 回滚自愈桌面 UI 回归）与 `node scripts/slint-release.mjs check v2.0.1`；
  - 本机真机环境已实测 `apps/translate-worker` `en-zh`/`zh-en` 模型推理、Cloudflare Workers AI 在线网关往返与实机模型对比，以及本地 Linux GNOME Wayland 桌面 `clippy-slint` 上下左右自由滚屏长截图人工实测。
- **远端发布门禁**：打标发布前须确认同一发版 SHA 在 GitHub Actions 上的 `Check (ubuntu-22.04)`、`Native Check (windows-latest)` 与 `Native Check (macos-latest)` 三项检查全部为 `success`。
- **真机环境已知边界**：Windows（Win32 外置长截图边框 / `WDA_EXCLUDEFROMCAPTURE` / `CREATE_NO_WINDOW` / `\\?\` MSI 升级 / WiX CustomAction / NSIS `/P` / CRT PE 闭合）、macOS（`SCContentFilter` 多窗排除 / `AudioStream` / Apple Silicon & Intel `Accelerate` 后端与签名）、GNOME Shell 45–51 Wayland 扩展 v8 边框（需注销重登加载）及 `.deb` 真机 `apt purge`/`upgrade` 生命周期仍待对应真机 QA 实测验收；`apps/legacy-tauri/`（`v0.1.x`）日常 CI 默认不构建。

## v2.0.0

### 核心亮点

- **Slint 1.19.0 原生重构**：脱离 WebView / Tauri / GTK 运行时，Linux 实机空闲 PSS 降至约 18–23 MiB（对比 v0.1.x 约 151 MiB），兼容 `v0.1.21` SQLite 数据库并在首次升级时自动备份历史与设置。
- **随包离线 PP-OCRv6 + 方向校正**：正式与 QA 安装包内置 PP-OCRv6 Small 检测/识别、PP-LCNet 行方向与按需整图方向模型及 ONNX Runtime CPU 运行库（无需 Python 或 Tesseract），支持原生段落排版与可选本机 EdgeGNN 权重。
- **截图与贴图内联编辑**：多屏冻结选区、窗口悬停速选、四向自动长截图、VP9/Opus 双声源区域录屏与录屏库内原生回放（无需 `ffplay`）；贴图支持内联 17 项编辑工具、滚轮 `25%..=400%` 缩放、`Ctrl/Cmd + 滚轮` 无黑底透明调节与窗口置顶。
- **跨平台边界与验签更新**：统一 Linux（X11 / GNOME Wayland v7 / KDE KWin / Sway）、Windows（WGC / WASAPI / 随包 MSVC CRT 校验）与 macOS（ScreenCaptureKit / CoreAudio / Intel & Apple Silicon）后端分发与包内验签升级。

### 原生架构、性能与安全基线

- **Slint 1.19.0 原生桌面栈与共享分层**（`SLINT-UI-MIGRATION-01`、`SLINT-MIGRATION-CLOSURE-01`）：构建独立共享 Rust crate 边界（`clippy-core`、`clippy-private-files`、`clippy-platform`、`clippy-storage`、`clippy-capture`、`clippy-vision`、`clippy-media`、`clippy-translate`、`clippy-update`、`clippy-ocr-protocol`）；`apps/legacy-tauri/` 保留 `v0.1.x` 维护线。
- **渲染器与桌面合成修复**：Linux x64 正式与默认 QA 包采用 `Skia` 软件渲染，Windows、macOS 与默认开发构建采用 `FemtoVG`；内置修补 `softbuffer 0.4.8` 与 `i-slint-renderer-skia 1.19.0`，修复 Wayland ARGB32 透明窗口黑底、混合 DPI 拖屏撕裂及悬浮阴影裁切。
- **内存、线程与存储回收**：内置修补 `zbus 5.19.0` 消除 `async-io` 与 `tokio` 混用时的 18 个空闲 worker 线程；Brotli 压缩捕获字体并去除 `font-weight: 500` 中文字重驻留；新建与旧版迁移 SQLite 启用 `PRAGMA auto_vacuum = INCREMENTAL` 并配合 `PRAGMA shrink_memory` 与低阈值内存归还。
- **供应链与 RustSec 安全刷新**（`PROJECT-REVIEW-HARDENING-01`）：升级 `rusqlite`/SQLite、URL、Rustls/WebPKI、`tokio`/`rustix` 及无撤回依赖（`async-executor 1.14.1`、`clipboard-win 5.4.3`、`pin-project-lite 0.2.19`），`cargo-audit` 扫描保持 0 已知漏洞。

### 剪贴板主面板、预览、编解码与多窗口体验

- **主面板与真实偏移分页**（`SLINT-UI-PARITY-01`、`SLINT-HISTORY-THUMBNAILS-01`、`SLINT-UI-COMPONENTS-01`）：`380×500` 整宽列表取消 200 条硬上限，改用 `clippy-storage` 真 SQLite 偏移分页（每页 50 条，滚动触底及 `End`/方向键自动续载）；为可见图片条目异步加载可释放缩略图；合并快速搜索输入并保持筛选与选中稳定；列表行采用非挤压三图标渐变浮层（`Favorites` 左侧镜像）；补齐 `WASD`/方向键、`Space`/`Enter`、`1-9`/`0` 快贴、`Ctrl/Cmd+P` 贴图选中条目、`200 ms` 失焦自动隐藏状态机与未收藏敏感项定期清理。
- **右侧富预览与动作启动器**（`SLINT-HISTORY-PREVIEW-01`、`SLINT-RICH-PREVIEW-01`、`SLINT-LAUNCHER-01`）：`Tab` 展开 `HistoryPreviewPane`，支持纯文本选取、安全 HTML 渲染、表格横向滚动与单元格复制、21 种语言代码语法高亮、透明 PNG 查看以及按需识字与显式提交翻译；`Ctrl/Cmd+K`（支持在列表和预览聚焦时唤起）打开原生动作启动器。
- **独立编解码窗口与文本翻译工作台**（`SLINT-CANVAS-TOOLS-01`）：按 `` ` `` 打开 `920×600` 独立 `CodecWindow`（21 项本地编解码/哈希/JWT/JSON/时间戳与进制解析、智能识别与 `<= 100 KiB` 实时计算，打开时豁免主面板自动隐藏）；文本工具箱支持 Markdown/翻译双栏对照、历史恢复、6 类翻译服务（系统钥匙串凭据）、敏感内容拦截及内存解码原生 MP3 朗读（无外部播放器子进程）。
- **双栏设置窗与系统托盘**（`SLINT-UI-PARITY-01`、`SLINT-SHORTCUT-RECORDER-01`）：`780×620` 双栏设置页提供 6 套主题实时预览（Light / Dark / Nord / Solarized / Rose / Midnight）与多窗实时同步、实体快捷键录制与冲突校验（含 `Ctrl+1..4` 分页与 `Esc`）、系统语言跟随/`zh-CN`/`en` 即时切换、原生文件选择器与独立线程 ZIP 备份导出；系统托盘按 `Running`、`Clipboard`、`Capture`（含 `More` 子菜单：`Screenshot in 3 seconds`、`Save screens to PNG`、`Open PNG…`）、`Settings`、`Quit` 分区，支持托盘级贴图快捷键与守护自愈重连。

### 截图、贴图内联编辑、长截图与区域录屏

- **多屏截图选区与即席标注**（`SLINT-NATIVE-PIPELINE-01`、`SLINT-CAPTURE-TOOLBAR-01`、`SLINT-CAPTURE-MARKUP-01`）：支持多显示器与混合缩放/旋转屏（X11 / GNOME Wayland / KDE KWin / Sway / Windows / macOS）单会话冻结取帧、窗口悬停速选、自由重框选、选区旁双排避让工具栏、直接标注撤销重做，以及直接复制、保存、扫码、OCR、贴图、启动长截图或区域录屏。
- **贴图浮窗内联编辑与工作区**（`SLINT-PIN-WORKSPACE-01`、`SLINT-PIN-TOOLBAR-01`、`SLINT-CANVAS-TOOLS-01`）：取消独立编辑窗口，将 17 项画布工具与 6 色调色板直接内联进 `PinnedWindow`（含实时草稿预览、对象拖动/选中/删除/橡皮擦、无损裁剪、灰度/亮度/对比度/饱和度/圆角调节，以及无覆盖分组修订持久化）；支持鼠标滚轮 `25%..=400%` 平滑缩放、`Ctrl/Cmd + 滚轮` `15%..=100%` 无黑底透明调节、窗口置顶（含 GNOME `PlaceWindow`）、高频操作 `40 ms` 合并防抖与关闭冲洗落盘、右键上下文菜单、`820×640` 分组贴图工作区及独立 `Image Viewer`（支持可编辑工程 PNG 导入恢复）。
- **四向长截图**（`SLINT-NATIVE-PIPELINE-01`、`SLINT-MIGRATION-CLOSURE-01`）：支持跨平台四向自动滚动与手动追加、低置信偏移拒绝、撤销、一键复制/保存/贴图/查看器打开，桌面变化或人工接管时安全止停；GNOME Wayland 1× 输出选区直采将连续取帧 P95 由 37.5 ms 降至 1.4 ms。
- **VP9/Opus 区域录屏与原生回放**（`SLINT-MIGRATION-CLOSURE-01`）：框选直接录制带 BT.709 有限范围色彩标记的 VP9/Opus WebM，支持无声、系统音频、麦克风或双声源混音（Linux PipeWire / Windows WASAPI / macOS ScreenCaptureKit + CoreAudio）、隐藏防录制的悬浮控制条与中断分段自动恢复；录屏库内置原生音视频解码播放（Linux PulseAudio / Windows WASAPI / macOS CoreAudio），同时兼容播放旧版 MJPEG AVI，无需外挂 `ffplay`。

### 随包离线 OCR 与条码识别

- **离线 PP-OCRv6 与方向/排版管线**（`SLINT-NATIVE-OCR-LAYOUT-01`）：正式与 QA 包内置独立 `clippy-ocr-worker`、PP-OCRv6 Small 检测与识别、PP-LCNet x0.25 行方向分类与按需触发的 PP-LCNet x1.0 整图方向模型及 ONNX Runtime CPU 运行库（不依赖 Python）；默认 1280 px（源图长边 `>= 1920 px` 时 1600 px）检测上限、原图两行分批识别、全路径流式 SHA-256 校验；144 张纯文字图基准去空白字符错误率从 3.53% 降至 0.50%。
- **原生段落划分与可选 EdgeGNN**：原生排版结合缩进、标题字号、相邻行距并保护多行代码块；数据目录放置 `ocr-edge.json` 可加载本机已授权 EdgeGNN ONNX（辅助同栏弱段距并标记 `ppocrv6-small-rust-v3+edgegnn`，异常或缺失自动说明原因并回退原生分段），设置页分别展示随包引擎与本地模型状态；识字窗支持按源图行框/段落复制与显式翻译，源码构建保留本机 Tesseract 5 回退。
- **多端条码与二维码扫描**：截图选区、贴图、图片查看器与动作面板支持识别多种码制并保留源图定位点，支持单条或全部复制。

### 多平台系统接口、升级兼容与发布交付

- **四层跨平台架构收敛**（`SLINT-PLATFORM-COMPAT-01`、`SLINT-PLATFORM-ARCH-01`、`SLINT-MIGRATION-CLOSURE-01`）：在 `clippy-private-files` / `clippy-platform` / `apps/slint/src/app/host.rs` 收敛 `Capabilities::{current, probe}` 自动分发边界，规范跨平台快捷键（X11 / GNOME Wayland gsettings / XDG GlobalShortcuts Portal / Windows / macOS）、系统文件选择器与平台健康度展示：
  - **Linux**：适配 GNOME Shell v7 扩展（窗口速选、`ActivateWindow`、`PlaceWindow`）、Mutter ScreenCast、RemoteDesktop/Clipboard Portal 全生命周期授权与遗忘、KDE KWin/Sway ScreenCast 复用、`StatusNotifierWatcher` 托盘自愈重连、显式 X11 过滤残留 Wayland 变量及无会话 D-Bus 时的单实例文件锁唤醒回退。
  - **Windows**：WGC 单会话截图与录屏、任务栏重建后托盘恢复、系统剪贴板事件监听，以及在构建与验证门禁中随包校验 MSVC CRT 运行库与 PE 闭合边界。
  - **macOS**：ScreenCaptureKit（12.3+）/ CoreGraphics 采帧、CoreAudio 回放与系统声/麦克风录制、`CGPreflightPostEventAccess()` 授权状态探测，以及 Apple Silicon 与 Intel（`MACOSX_DEPLOYMENT_TARGET=11.0`）双架构独立 OCR 资源准备与签名核验。
- **平滑升级与发布交付**：首次启动从 `v0.1.x` 升级时在数据目录自动创建 `before-slint-v0.2` 一致性快照并清除快照中的非收藏敏感条目，保留普通历史、收藏与原配置并协调旧版单实例锁；保持旧版桌面启动入口、Windows MSI 升级标识及 `latest.json` 更新清单兼容，支持 Linux deb（PackageKit）/ AppImage、Windows NSIS / MSI 与 macOS 双架构包内验签升级与失败回滚；安装包随附完整第三方许可（含 `AboutSlint`、Skia、`rxing` Apache-2.0、ONNX Runtime 等）及 `BUILD-INFO-*.json` 溯源元数据。

### 验证覆盖与已知边界

- **自动化门禁与回归**：Linux x86_64 本机已通过完整 `./scripts/ci-local.sh`（15/15 通过、0 跳过）、`resolve-release-backend.mjs v2.0.0`、`slint-release.mjs check v2.0.0`、4 项真实随包 PP-OCRv6 集成测试（含四向旋转与大图）、Windows/macOS 核心共享平台层交叉 Clippy，以及版本迭代期 `--features linux-release,qa-build` 双后端（`winit-femtovg` / `winit-skia-software`）全 9 组隔离 X11 QA（150 项 `PASS`）、隔离 GNOME 50.1 / Sway / KWin 6.6.7、Ubuntu 22.04/26.04 打包与 Wine 交接回归；发布流水线在出包前强制核验同一发版 SHA 的三平台远端原生 CI（`Check (ubuntu-22.04)`、`Native Check (windows-latest)`、`Native Check (macos-latest)`）及四平台安装包签名、Windows CRT PE 闭合与 `latest.json` 清单校验。
- **实机环境已知边界**：物理多屏混合缩放、Windows 实机（任务栏重建、WGC 多屏、WASAPI 双声源录屏、自签名 SmartScreen 提示）、macOS 双架构实机（Retina 混合 DPI、ScreenCaptureKit / CoreAudio 系统权限、ad-hoc Gatekeeper 提示）、GNOME Shell 扩展 v7 注销重登生效，以及真实用户环境从 `v0.1.21` 原地升级与回滚仍以各平台实体机反馈为准。

## v0.1.21

### 2026-10-19 发布打包依赖对齐

- 对齐 Rust 与 npm 两侧的 Tauri core、CLI 和 updater minor 版本，修复普通 lint/test 通过但
  `tauri build` 在真正打包前拒绝执行的问题；新增锁文件结构守卫，后续版本漂移会在前端测试中失败。
- DEB 不再由维护者脚本移走 dpkg 管理的 `Clippy.desktop`：隐藏兼容入口、可见 app-id 入口及
  两套 app-id 图标现在都进入包清单；升级自旧版本时仅从包内同字节副本恢复被旧 `postrm`
  删除的文件，安装后 `dpkg -V clippy` 保持干净。

### 2026-10-19 项目审查安全与资源加固

- 修复完整项目审查中确认的联网、tmux、敏感内容、IPC 负载与供应链边界：URL 预览现在对
  实际连接地址 fail closed，关闭代理/重定向并限制并发、时间、响应和元数据大小；favicon
  由后端验证后转为有界 data URL。tmux 首次启用会私有备份六个受影响按键，禁用时原样恢复，
  新实现不占用全局 hook。剪贴板文本/HTML 单表示限制为 1 MiB，列表与事件只发送 2048
  Unicode 字符摘要，焦点详情和图片按需读取；敏感 token、Bearer、JSON/赋值、AWS secret
  与私钥头检测补齐，相同内容不能从敏感降级。
- 删除未接入产品入口的旧 Vanilla 列表/行渲染器，React 列表成为唯一实现；升级 DOMPurify、
  source-map-js、undici、quick-xml、rustls 与 ZIP 链路，所有 workflow action 固定到完整 SHA，
  Dependabot 覆盖 Actions/npm/Cargo，并增加 npm 与 RustSec 审计。RustSec 复核为 0 个
  vulnerability、10 个默认允许的 unmaintained/unsound warning；这些 warning 未冒充修复。
- 完整 Linux 本地门禁 27/0/2，跳过非宿主交叉 lint 与 AppImage 可视 smoke；额外
  `cargo audit` 和两类 `npm audit` 均以 0 漏洞退出。未重新测量真实桌面 PSS，不宣称具体内存
  降幅；历史数据库中的超大正文不追溯删除。真实 tmux server、公开网站、Windows/macOS、
  安装包及同 SHA 原生 CI 尚未验证，不计为通过。详见
  `docs/reviews/2026-10-19-project-review-hardening-review.md`。
  （需求：`PROJECT-REVIEW-HARDENING-01`；见
  `docs/superpowers/specs/2026-10-19-project-review-hardening.md`）

### 2026-10-19 Linux 设置页 WebProcess 复用

- Linux 设置页在主窗口存在时复用其 WebKit WebProcess，主窗口缺失时保留独立建窗回退；
  同步/异步主线程派发、失败与两秒超时都有自动化合同，超时后不会盲目回退生成重复窗口。
  隔离 release/X11 实测打开设置页前后均只有一个 `WebKitWebProcess`，720×560 页面加载、
  主题切换和受保护关闭正常。相同采样流程中，打开增量 PSS 从 85,950 KiB 降至
  17,401 KiB（单次样本降低 79.8%）；PSS 受共享库与环境影响，不代表跨设备绝对收益。
  无主题切换的设置页关闭 15 秒后仍有 6,645 KiB PSS 热缓存留存，因此只宣称降低打开期间
  的进程固定成本与峰值。完整 Linux 本地门禁 25/0/2，非宿主交叉 lint 与 AppImage 可视 smoke
  未启用；Linux Xvfb 无窗口管理器，Wayland、Windows/macOS、安装包及同 SHA 原生 CI 尚未验证，
  不计为通过。详见
  `docs/reviews/2026-10-19-linux-settings-webprocess-sharing-review.md`。
  （需求：`docs/superpowers/specs/2026-10-19-linux-settings-webprocess-sharing.md`）

### 2026-10-19 UI 窗口壳层与六主题一致性

- 设置窗口改用与 Viewer、Launcher、录屏库和 Pin 工作区一致的自绘窗口壳层，提供拖动、
  双击最大化、最小化、最大化/还原和关闭控件；关闭继续先恢复快捷键再销毁窗口，失败时保留输入。
  录屏库与 Pin 工作区移除硬编码 light/dark 配色，改为完整消费 light、dark、nord、
  solarized-light、rose、midnight 六套主题 token。公共标题栏、控制按钮与状态色集中维护，
  各窗口仍保留自己的尺寸和内容布局。
  Linux 隔离 Tauri/X11 smoke 已确认设置页为无重复系统标题栏的 720×560 窗口，逐项切换六主题
  并确认持久化与真实 WebView 渲染，关闭后对应 WebKit 子进程退出；该环境没有窗口管理器，不能
  替代真实桌面的拖动、缩放、最小化和最大化验收。Linux 真实桌面及 Windows/macOS QA 尚未执行，
  不计为通过；完整 Linux 本地门禁 25/0/2，非宿主交叉 lint 与 AppImage 可视 smoke 未启用。
  本项不宣称降低运行内存。
  （需求：`docs/superpowers/specs/2026-10-19-ui-shell-theme-unification.md`）

### 2026-10-04 查看器原子更新API兼容

- 修复 Rust stable 1.99 下查看器三处 `fetch_update` 弃用警告导致严格 Clippy 门禁失败。
  使用自 1.95 可用的标准库 `try_update`，保持原闭包、AcqRel/Acquire 顺序、状态转换和
  返回值处理；原测试正文和超时未改，不降低警告门禁或固定旧 CI 工具链。
  关联 VIEWER-ATOMIC-API-01 / WIN-NATIVE-01，规格见
  `docs/superpowers/specs/2026-10-04-viewer-atomic-api-compat.md`。
  原 228cc935 CI run 37166791297 及失败日志保留；修复源码
  `71a0a0a85dfb55c12f3d6c08b32f1f4842ea33db` 的 Linux 完整门禁为 25/0/2，
  同 SHA GitHub Actions run 37168304825 的三项原生与四项录屏原型 job 全部成功。
  Windows runner 不替代 Windows 本机完整默认/QA 门禁；原 228cc935 release/安装包来源不改，
  真实安装、桌面与设备验收仍未执行。分层证据见
  `docs/reviews/2026-10-19-viewer-atomic-api-compat-review.md`。

### 2026-10-04 QA MSI运行库来源清单

- 修复 QA MSI 的 CRT 来源清单落盘名称与部署验证器不一致的问题。staging 源文件采用
  `windows-qa-vc-runtime.json`，与 `licenses/` 下最终名称一致；生产验证器拒绝旧名映射，
  保留原签名、完整版本、源码、清单/DLL 字节、架构和递归依赖校验。
  原源码真实 QA MSI 解包为 `licenses/PROVENANCE.json`，部署验证器 exit 1 / ENOENT；
  同源码 NSIS exit 0，两个包的十份 CRT 原字节保持，不计真实启动失败。
  同四项新回归在旧实现为 80 passed / 4 failed，修复后原合同共 84/0；干净228cc93完整
  Windows门禁33/0/1、前端81/1409、默认1341/QA1493各5ignored，新增四项已含总数。
  新QA MSI/NSIS均通过canonical清单/十份CRT文件验证；EXE复用8889192，未计当前SHA release编译。
  详见 `docs/reviews/2026-10-04-windows-qa-msi-provenance-review.md`。
  W86补充同源码228cc93默认/显式QA release编译及PE/CRT/canonical部署文件验证，见
  `docs/reviews/2026-10-04-windows-qa-msi-provenance-release-review.md`（WIN-NATIVE-01）。
  W87补充当前编译/资源同源码228cc93的默认/QA NSIS/MSI文件核对，QA清单/十份CRT
  验证均通过；四包实际NotSigned，详见 `docs/reviews/2026-10-04-windows-current-package-file-review.md`。
  同 SHA CI、安装升级卸载、无 CRT 系统启动、设备/桌面和其它平台仍未验。
  （需求：`WIN-QA-MSI-PROVENANCE-01`；见 `docs/superpowers/specs/2026-10-04-windows-qa-msi-provenance.md`）

### 2026-10-03 WASAPI激活边界包尾

- 修复 Windows 录屏音频包跨越启动/恢复下界时，有效后半段及后续拆块被整包丢弃的问题。
  按原48kHz样本网格删除旧前缀，保留合法PCM、序号、之后完整块和原包末尾；包含边界，
  非整样本下界向上取首个合法样本。只裁切已复制PCM，原QPC、GetBuffer/ReleaseBuffer、
  Start/Stop/Reset、格式/队列预算、暂停控制和默认录屏关闭保持。
  原整包谓词提取对照2 passed / 5 failed，修复后同回归原字节7/0；不计真实设备复现。
  干净`88891927654717a3d7524c6d94648daca4ad102a` Windows完整默认/QA门禁33/0/1 Linux smoke skipped，
  默认1341/QA1493各5ignored、前端81/1405；七项两图14次执行已含总数，重叠图不累加。
  W84补充同SHA默认/显式QA release编译和PE/CRT文件验证，真实启动未验；见
  `docs/reviews/2026-10-04-windows-wasapi-activation-tail-release-review.md`（WIN-NATIVE-01）。
  同SHA CI、其它宿主与真实首包/暂停恢复/设备/交付仍未验；旧00f release保留实际来源。
  旧失败根因保持未明；见 `docs/reviews/2026-10-03-wasapi-activation-tail-review.md`。
  （需求：`WIN-WASAPI-ACTIVATION-TAIL-01`；见 `docs/superpowers/specs/2026-10-03-wasapi-activation-tail.md`）

### 2026-10-03 长截图取消输入

- 修复 Windows 原生长截图取消后，旧后台线程仍能发起滚动、聚焦或恢复光标的问题。
  输入许可按会话共享并不可逆撤销；取消先使 manager lease 失效，再等待已进入的输入调用结算，
  不等待 settle、抓帧或像素处理。保留目标/权限复核、原物理坐标、等待期限和图像质量门。
  提取原无撤销调用边界的受控原生对照0 passed / 4 failed，非真实OS输入复现。
  同三份回归文件原字节修复后4/0；干净 `00f40cc5cf8b3cf3c332dc7cce6be47cd07aefcc`
  Windows默认/QA完整门禁33/0/1 Linux smoke skipped，默认1334/QA1486各5ignored、前端81/1405，
  新4项已含总数、两图重叠不累加。共享原生路径影响Windows/X11/macOS，Wayland原Portal取消保持；
  W82补充同SHA默认/显式QA release编译和PE/CRT文件验证，真实启动未验；见
  `docs/reviews/2026-10-03-windows-longshot-input-cancel-release-review.md`（WIN-NATIVE-01）。
  同SHA CI、其它宿主和真实取消/输入/DPI/权限仍未验。已进入的输入调用先结算，
  不撤回OS队列事件或保证API不阻塞；见 `docs/reviews/2026-10-03-longshot-input-cancel-review.md`。
  （需求：`WIN-LONGSHOT-INPUT-CANCEL-01`；见 `docs/superpowers/specs/2026-10-03-longshot-input-cancel.md`）

### 2026-10-03 录屏测试诊断

- session/AV encoder 合成测试在测试线程 unwind 时保留原目录，并尽力将 JSON 绝对路径写入
  测试输出；成功测试仍清理，原断言、等待期限和失败退出码保持。仅测试图生效，不改变产品
  录屏、worker、媒体或权限行为。旧失败的临时文件已丢失，不能用此项解释历史根因；强杀、
  abort/OOM 和系统临时目录清理不保证保留。
  同正文受控目录诊断原API0/1、修复后1/0，原文件及日志保存；该固定字节诊断不含有效媒体。
  干净 `e50192f3a51070b12b00d5b9e01087f1ffc5fb27` Windows 默认/QA完整门禁33/0/1 Linux smoke skipped；
  默认1330/QA1482各5ignored，前端81/1405，新7项已含总数、两图重叠不累加。
  此项只修复测试诊断，产品修复仍49。当前源码release/同SHA CI、设备/桌面及其它宿主未验，
  旧d05 release仅保留原SHA编译/文件证据；见 `docs/reviews/2026-10-03-recording-test-artifacts-review.md`。
  （需求：`WIN-RECORDING-TEST-ARTIFACTS-01`；见 `docs/superpowers/specs/2026-10-03-recording-test-artifacts.md`）

### 2026-10-02 音频设备目录并发刷新

- 修复首次设备查询迟到完成时覆盖启动重试的新目录，导致当前设备选择被判为过期的问题。
  后端在异步枚举前预留查询身份，只有当前查询可发布一次；旧完成不能覆盖或复活目录。
  caller 绑定、10分钟有效期、32目录与设备/标签预算、一次消费及系统默认选择保持。
  原 API 受控完成顺序诊断复现 `StaleCatalog`；新接口目录合同16/0、前端定向63/0，
  新增8项 Rust 和2项前端保护，不把新接口测试冒称同字节原 API 对照。
  干净 `d05cd3e478934722273a33fb88c841648aeb1ef5` Windows 默认/QA完整门禁33/0/1 Linux smoke skipped；
  默认1324/QA1475各5ignored、前端81/1405，新用例已含总数、两图重叠不累加。
  W78补充同SHA默认/QA release编译和PE/CRT文件核对，实际启动未验；见
  `docs/reviews/2026-10-02-windows-audio-catalog-order-release-review.md`（WIN-NATIVE-01）。
  同SHA CI、其它宿主、原生设备/桌面仍未验。
  默认录屏仍关闭，旧失败根因保留未明。
  （需求：`REC-AUDIO-CATALOG-ORDER-01`；见 `docs/superpowers/specs/2026-10-02-audio-catalog-refresh-order.md`）

### 2026-10-02 混音停止输出预算

- 修复活跃混音停止时按整个剩余控制时间段提前生成全部PCM的问题，停止尾部按最多一秒
  批次排出、单块仍最多20ms；保留完整合法PCM、缺包静音、固定增益和最终控制下界。
  音频worker同步循环排空后才封尾，后续批错误与原pipeline背压继续失败关闭。
  原API适度有限间隔的合成对照2 passed / 7 failed；worker/完整owner的分批夹具证明新增
  读取合同需要同步，不冒称原生单批尾部已漏包。录屏领域501/0，干净 `2bb12f9eeb04f98217189c197ecafef83b326604` Windows完整门禁33/0/1；
  默认1316/QA1467各5ignored，前端81/1403，新10项已含总数、两图重叠不累加。
  完整合成owner保留60ms/2880有效PCM；后续批错误为interrupted，真实codec文件核对通过，不计设备验收。
  W76补充同SHA默认/QA release编译和PE/CRT文件核对，实际启动/设备未验；见
  `docs/reviews/2026-10-02-windows-mixed-stop-ready-bound-release-review.md`（WIN-NATIVE-01）。
  旧完整测试模块/期限保持；当前同SHA
  CI、其它宿主、设备/桌面和长时同步未验，默认录屏仍关闭。
  （需求：`REC-MIXED-STOP-READY-BOUND-01`；见 `docs/superpowers/specs/2026-10-02-mixed-stop-ready-bound.md`）

### 2026-10-02 混音暂停后正常停止

- 修复混音录音暂停后直接停止时生成暂停区间静音、导致原 worker 和完整 A/V 会话失败的问题。
  暂停状态只封闭停止控制时间线，不生成 PCM；真实停止失败、控制倒退、异常格式和暂停中的
  意外尾块仍明确失败，原 worker 暂停中入队保护保持。同字节原 API 十二项基线 6 passed / 6 failed，
  修复后全部通过，录屏领域 491/0，原119份录屏文件的旧完整测试/期限保持。
  原完整合成会话由 AlreadyPaused/interrupted 变为 complete 20ms/2视频帧/960输入及有效PCM；
  VP9/Opus 文件解码确认保留已接受信号，不计设备验收。干净 `02005c98ee6ac52fd46e20c878a717f314fd90cc` 完整Windows门禁33/0/1 Linux smoke skipped；
  默认1308/QA1457各5ignored，前端81文件/1403passed，新12项已含总数、两图重叠不累加。
  W73补充同SHA默认/QA release与PE/CRT文件验证，实际启动未验；
  见 `docs/reviews/2026-10-02-windows-mixed-paused-stop-release-review.md`（`WIN-NATIVE-01`）。
  新12项（10两图/2仅QA）已含领域总数；当前同SHA CI、其它宿主、设备/桌面、
  安装器、多屏和长时同步未验；历史失败根因保留未明，默认录屏仍关闭。
  （需求：`REC-MIXED-PAUSED-STOP-01`；见 `docs/superpowers/specs/2026-10-02-mixed-paused-stop.md`）

### 2026-10-02 混音恢复首包与停止尾部完整保留

- 修复两路音源恢复时刻不同导致较早首包被拒绝，以及停止时刻不同导致较晚尾部被静音替代。
  恢复从较早原生下界开始，停止先分别验证两路，再排出共同末尾；原生 PCM/PTS、固定增益、
  Exact 校验和真实早停拒绝保持。同字节原 API 九项基线 1 passed / 8 failed，修复后全部通过。
  录屏领域 479/0，含新增9项（7两图/2仅QA）；原完整模块/期限保持。
  原完整合成 owner 停止40ms/1920输入PCM、恢复60ms/2880输入PCM；真实VP9/Opus文件解码
  确认有效首包和尾部保留，文件不计设备验收。干净 `b0b51f1196124383b9fc77cfc4ad22c21e8c3d84` 完整Windows门禁33/0/1 Linux smoke skipped；
  默认1298/QA1445各5ignored，前端81文件/1403passed；新9项已含总数、两图重叠不累加。
  W71补充同SHA默认/QA release与PE/CRT文件验证，实际启动未验；
  见 `docs/reviews/2026-10-02-windows-mixed-control-release-review.md`（`WIN-NATIVE-01`）。
  当前同SHA CI、其它宿主、设备/桌面、安装器、多屏和长时同步未验，默认录屏仍关闭。
  历史失败根因保持未明。（需求：`REC-MIXED-CONTROL-SKEW-01`；
  见 `docs/superpowers/specs/2026-10-02-mixed-control-skew.md`）

### 2026-10-02 混音输出帧与源控制边界一致

- 修复非默认录屏 QA 混音源的纳秒控制边界与 48 kHz 输出取整不一致：首块保持启动/恢复下界，
  派生控制覆盖完整 PCM 尾部；两路原生 PTS/样本、输入网格与 Exact pipeline 保持。
  同字节原 API 十项基线 2 passed / 8 failed，修复后通过；额外一项恢复取整中点保护，领域 470/0。
  合成原双轨 owner 生成 complete 20ms/2视频帧/960有效PCM（输入641帧），文件不计设备验收。
  干净 `4bc197767dfb04c7d067ee55c7744ea668dcde76` 完整Windows门禁33/0/1 Linux smoke skipped；默认1291/QA1436各5ignored，
  前端81文件/1403passed，新11项含总数、两图重叠不累加；当前 release/CI、其它宿主、设备/桌面、
  安装器和长时同步未验，默认录屏仍关闭，历史失败根因保持未明。
  （需求：`REC-MIXED-FRAME-BOUNDARY-01`；见 `docs/superpowers/specs/2026-10-02-mixed-audio-frame-boundary.md`）

### 2026-10-02 WASAPI 时间戳量化不再误拒连续 PCM

- 修复 100 ns QPC 精度与 48 kHz 块时长相差几十纳秒时录音被中断的问题。
  Windows 源和队列只容忍一个刻度以内的差异，媒体区间对齐；原始时间戳、PCM 和公共暂停扣时保持。
  Exact 源与混音输出仍严格校验，真实重叠、倒退、重复和迟到 PCM 不放宽。
  原 API 合成诊断 4/0，确认旧队列/worker/完整会话错误路径；新精度 API 的绿色保护单独记录。
  修复后领域 459/0，含新增17项（15两图/2仅QA），原完整模块/期限保持。
  完整合成双轨会话 complete 40ms/4视频帧/1920PCM；真实codec/文件不计设备验收。
  干净 `aac5e0a728d46adc7bd7603188f41b9380138650` 完整Windows门禁33/0/1 Linux smoke skipped；默认1281/QA1425各5ignored，
  前端81文件/1403passed，两图重叠，新项已含总数。W68已补充同SHA默认/QA release与PE/CRT文件验证，实际启动未验；
  见 `docs/reviews/2026-10-02-windows-qpc-precision-release-review.md`（`WIN-NATIVE-01`）。
  当前SHA CI、其它宿主、设备/桌面、安装器、
  设备时钟漂移/长时同步、多屏/混合DPI仍未验，历史失败根因保持未明；默认录屏入口仍关闭。
  初版门禁一项旧分段测试清单写入os error 5；同SHA隔离及完整复查通过，首次根因仍未明，原日志保留。
  （需求：`REC-WASAPI-QPC-PRECISION-01`；见 `docs/superpowers/specs/2026-10-02-wasapi-qpc-precision.md`）

### 2026-10-02 音频恢复边界与 Windows 控制时间排序

- 修复恰好从恢复时刻开始的合法首块PCM被误拒绝；首块只允许一次，迟到/重复和背压原子性保持。
  Windows控制时刻严格晚于前一次且不早于PCM包末尾，溢出明确终止；原生PTS不重写。
  原七项夹具2/5，修复领域442/0=原429+新13（12两图/1仅QA，六新API绿色保护）。
  原完整合成AV会话由错误/interrupted变为complete 280ms/28帧/13440PCM，独立文件核对。
  干净 `56d750c8b482108b15ebb5dd2787e418bdceecb6` 完整Windows门禁33 passed / 0 failed / 1 Linux smoke skipped；
  默认Rust1266/QA1408各5ignored，两图重叠不累加；前端81文件/1403passed。
  新增13项实际运行次数为12两图/1仅QA，录屏领域/新项已含总数。旧完整模块/期限保持，默认录屏仍关闭。
  W66已补充同SHA默认/QA release编译、PE和CRT文件核对，实际启动未验；
  见 `docs/reviews/2026-10-02-windows-audio-activation-release-review.md`（`WIN-NATIVE-01`）。
  当前SHA CI/其它宿主/设备/桌面/安装器/多屏/长时同步与历史失败根因保留未验。
  （需求：`REC-AUDIO-ACTIVATION-BOUNDARY-01`；见 `docs/superpowers/specs/2026-10-02-recording-audio-activation-boundary.md`）

### 2026-10-02 双轨暂停和恢复共用媒体扣时

- 修复视频/音频控制耗时不同造成的恢复后错位及多次暂停累积偏差；只扣除两源均已
  暂停的区间，较晚音频恢复的真实空洞由原编码链补齐，原源时间戳拒绝下界保持。
  同字节八项原API对照原2/6；修复领域429/0=原415+新14，仅QA，含六条后增保护。
  实际合成会话WebM从560 ms/56帧/26880 PCM变为580 ms/58帧/27840 PCM，独立文件核对。
  干净 `003fe2dc642627b9c6a071bf629be89342973941` 完整Windows门禁33/0/1 Linux smoke skipped；
  默认Rust1254/QA1395各5ignored，前端81文件/1403passed，两图重叠不累加。
  六个旧完整测试模块/期限保持；默认录屏仍关闭。
  W64已补充同SHA默认/QA release编译、PE与CRT文件核对，实际运行仍未验；
  见 `docs/reviews/2026-10-02-windows-av-timeline-release-review.md`（`WIN-NATIVE-01`）。
  当前SHA CI/其它宿主/设备/桌面/安装器/多屏/长时同步未验，历史失败根因保留。
  历史7579222 release与45769c9已安装包不含本修复；合成源/真实codec文件不计设备验收。
  初版门禁两条旧分段测试5秒等待超时，同SHA隔离4/0；失败记录保留，根因未证明。
  （需求：`REC-AV-CONTROL-TIMELINE-01`；见 `docs/superpowers/specs/2026-10-02-recording-av-control-timeline.md`）

### 2026-10-02 视频源控制后的时间线错误终止录制

- 修复源已暂停/恢复后，pipeline拒绝操作但采集线程继续、后续Stop覆盖控制错误并提交complete的问题。
  原错误同时交给请求者与线程join，原owner回收资源并保留interrupted；前置状态拒绝仍可继续。
  同字节八项旧API故障合同原0/8、修复领域415/0=原407+新8（7两图/1仅QA）；实际清单/媒体保留。
  干净 `75792220cea374dd2f1e6526122be30dad328e6a` 完整Windows门禁33 passed / 0 failed / 1 Linux smoke skipped；
  默认Rust1254/QA1381各5ignored，两图重叠不累加；前端81文件/1403passed。
  八项新合同实际次数为7两图/1仅QA，已含Rust总数；原完整worker与前置状态合同保持。
  合成源故障/真实文件codec不能代替WGC/WASAPI、桌面或长时同步。
  W62 已补充同 SHA 默认/QA release 编译、PE 与 CRT 文件核对，实际运行仍未验；
  见 `docs/reviews/2026-10-02-windows-control-release-review.md`（`WIN-NATIVE-01`）。
  当前CI/其它宿主/设备/安装器/多屏与两个历史失败原因保留未验。
  （需求：`REC-VIDEO-CONTROL-FAILURE-01`；见 `docs/superpowers/specs/2026-10-02-recording-video-control-failure.md`）

### 2026-10-02 视频录屏控制先核对状态

- 修复无音频录屏在首帧前暂停失败后，平台流已被停止、后续首帧无法接收的问题。
  同时拒绝重复暂停与未暂停恢复的源副作用；正常控制、源错误、Stop、时钟/FPS与预算保持。
  干净 `4eb65d8218c22e9909ab7dd9d5d16c59c548a4a4` 完整Windows门禁33 passed / 0 failed / 1 Linux smoke skipped；
默认Rust1247/QA1367各5ignored，两图重叠不累加；前端81文件/1403passed。
新7两图/新1仅QA的实际运行次数核对，已含在Rust总数；原source错误与旧控制合同保持。
  桌面停止；当前CI/其它宿主/设备/安装器/多屏/本SHA release未验。W53 AVI与旧Opus
  元数据查找的一次失败均保留，不能以本修复归因。
  （需求：`REC-VIDEO-CONTROL-PREFLIGHT-01`；见 `docs/superpowers/specs/2026-10-02-recording-video-control-preflight.md`）

### 2026-10-02 Windows 已提交录屏产物提升容忍短暂共享冲突

- 修复合法清单已提交后，分段/最终输出的短暂删除共享冲突导致录屏中止或恢复
  失败的问题。五个提交/恢复/remux 提升点复用原有有界重试；权限与永久冲突仍
  失败且保留已提交 partial，损坏文件仍按原哈希/长度拒绝，不更改提交顺序和预算。
  同字节八项旧API夹具原实现2/6（六条实际错误32）、修复领域393/0=原385+新8。
  干净 `830b12b43051efa7eebad36a3d1a4434975785b2` 完整 Windows 门禁33 passed / 0 failed / 1 Linux smoke skipped；
  默认Rust1240/QA1359各5ignored，两图重叠不累加；前端81文件/1403passed。
  新5在默认/QA两图、新3仅QA，已含在Rust总数；两个旧完整测试模块与原权限/恢复保护保持。
  三份运行期夹具字节相同，全部使用原API，无接口stub；原retry/probe算法与导出保持，十四份Rust输入绑定干净SHA。
  旧实现重放及finally恢复、最终领域与完整门禁的实际日志/输入哈希保留。
  W58 已补充本 SHA 默认/录屏 QA 原生 release 编译和 PE/CRT 文件核对，未启动或打包；
  见 `docs/reviews/2026-10-02-current-windows-release-review.md`（`WIN-NATIVE-01`）。
  桌面保持停止；设备/其它宿主/当前 CI/安装器/多屏/发布仍未验。
  W53 历史 AVI 超时根因仍未知，不能用本次受控共享错误归因。
  （需求：`REC-ARTIFACT-SHARING-01`；见 `docs/superpowers/specs/2026-10-02-recording-artifact-sharing.md`）

### 2026-10-02 Windows 录屏清单容忍临时共享冲突

- 修复 Windows 录屏清单被不共享删除的读取句柄短暂持有时，原子替换失败导致
  编码 session 提前退出的问题。只对 32/33，或原生删除访问探针确认共享冲突的
  错误 5，做最多 21 次/500 ms 的有界重试；权限拒绝、其它错误和已提升源不重试。
  私有文件/ACL/提交恢复顺序与帧率、队列预算保持，其它保存路径及其它平台不改。
  同字节运行期旧实现0/1（实际错误5）、修复领域385/0=原377+新8。
  干净 `d7c66bba93e3a439a72a23039267a85a190f5ce1` 完整 Windows 门禁33 passed / 0 failed / 1 Linux smoke skipped；
  默认Rust1235/QA1351各5ignored，两图重叠不累加；前端81文件/1403passed。
  新8在默认/QA两图内，已含在Rust总数；两个旧完整测试模块与原权限/恢复保护保持。
  运行期夹具字节相同，无接口stub；新七项API合同仅在绿色图，十一份Rust输入绑定干净SHA。
  旧实现重放及finally恢复、最终领域与完整门禁的实际日志/输入哈希保留。
  实际设备/桌面/安装器/当前 CI/其它宿主/多屏未验，桌面保持停止；本 SHA release
  未构建，W53 原 AVI 一次超时原因仍未知，不能归因于新的受控共享冲突。
  （需求：`REC-MANIFEST-SHARING-01`；见 `docs/superpowers/specs/2026-10-02-recording-manifest-sharing.md`）

### 2026-10-02 低帧率缓存帧等待期间消费音频

- 修复 1 FPS 下未交付 WGC 缓存帧限制视频下界，使实时 PCM 队列背压的问题。
  用原三十二包容量接收未封闭 slot 的部分音频，不提前固化可替换图像；全局/分段
  两条容量取最小值，先按 sample/CFR 边界切分，Stop 排空包队列后补齐尾部。
  源时钟、帧率、原生计数和三帧/包/PCM 预算保持；无源下界来源仍沿用旧等待。
  同字节运行期夹具旧实现0/1（实际Backpressure）、修复领域377/0=原364+新13。
  干净 `120b3add51e0d569cdc5e4442f0a4577c12f7b88` 完整 Windows 门禁33 passed / 0 failed / 1 Linux smoke skipped；
  默认Rust1227/QA1343各5ignored，两图不累加；前端81文件/1403passed。
  新13仅QA，已含在Rust总数内；原五个完整测试模块、Windows生产/原测试与严格reader保持。
  红绿运行期/bridge/helper字节相同，无接口stub；十八份Rust输入绑定干净SHA。
  最终旧实现重放与finally恢复、最终领域及完整门禁的实际日志/输入哈希已保留。
  实际设备/桌面/安装器/当前 CI/其它宿主/多屏未验，桌面保持停止；本 SHA release
  未构建，W53 原 AVI 用例一次超时原因仍保留。
  （需求：`REC-PENDING-FRAME-PCM-01`；见 `docs/superpowers/specs/2026-10-02-recording-pending-frame-budget.md`）

### 2026-10-02 Windows 静止画面时继续双轨录屏消费

- 修复有效首帧后长期没有新画面时，双轨录屏仍等待视频而使音频队列背压的问题。
  WGC 桥按同一时钟提供未来帧下界，旧缓存限制下界；只生成已封闭 CFR slot，保留
  后续真实帧替换与原生计数，周期提交使用共享 PCM/CFR 边界。1 FPS 等待期间查询
  元数据，真实帧采集上限不变；暂停停止查询，队列预算与严格文件检查保持。
  原两个实际 worker 用例均 Backpressure；扩大回归过程中修复了 1 FPS 同 slot PCM
  已前进时空闲补帧倒退游标的问题。最终同字节旧 merge 0/2、修复新23/原341，共
  领域364；七个原模块与原桥线程测试保持。干净 `6518661` 完整 Windows 门禁33/0/1
  （Linux smoke跳过），默认Rust1227/QA1330各5ignored，两图不累加；前端81/1403。
  新13两图/新10仅QA，领域与新增项已在Rust总数内；阶段361/3失败保留。
  其它宿主无源下界仍等待，实际设备/桌面/安装器/当前 CI/多屏未验，桌面保持停止。
  W53 未修改 AVI 用例的一次超时原因保留，本 SHA release 未构建。
  （需求：`REC-WINDOWS-IDLE-AV-01`；见 `docs/superpowers/specs/2026-10-02-recording-av-idle-frontier.md`）

### 2026-10-02 双轨录屏按 CFR 提交分段与量化排序

- 修复非 slot 对齐采集帧使恢复分段起点晚于视频 packet 时间、PCM 跨入旧段而提交失败的问题。
  分段与 PCM 拆分共享原 CFR slot 边界，同 slot 后到帧延后分段；原生 PTS 与预算保持。
  同时修复 15/30 FPS WebM 的 0.5 ms 量化使音频先于同时间视频、严格 reader 拒绝输出的问题；
  packet 比较、frontier 和 mux 输入统一量化。合法相邻全局 CFR 纳秒端点允许，主输出缺帧、
  非 CFR 起点与伪造 PCM/帧数仍拒绝。最终同字节原实现 3 passed / 9 failed，修复新十二项/
  原 329，共领域 341 passed；六个原测试模块与严格 packet 顺序/mux 保护保持。
  干净 `66ceffd` 完整 Windows 门禁 33/0/1（Linux smoke 跳过），默认 Rust 1214/QA 1307
  各 5 ignored，两图不累加；前端 81 文件/1403 passed，领域/新增项包含在 QA 内。
  首次完整门禁 32/1/1：未修改 AVI 分段提交用例 30 秒超时；单独 0.23 秒通过，
  同一干净 SHA 完整重跑通过，原失败与原因未定位保留。下一视频 head 缺失时的消费等待
  仍未完成；当前 CI/其它宿主/设备/安装器/多屏未验，
  桌面继续停止，本 SHA release 未构建。
  （需求：`REC-AV-CFR-SEGMENT-01`；见 `docs/superpowers/specs/2026-10-02-recording-av-cfr-segments.md`）

### 2026-10-02 双轨录屏空洞与停止尾段增量排空

- 修复已知下一视频帧/EOS 后，长空洞、停止尾段或恢复分段边界一次性编码单轨，耗尽
  三十二包重排队列而失败的问题。按 PCM 块交替推进两轨，保留真实视频 PTS、同 slot
  替换、CFR 最近帧填补、音频静音/padding 与 journal 统计；不扩大预算。
  同字节六项旧实现均 `InterleaveQueueFull`，修复新增十项/原 319，共领域 329 passed；
  三个原测试模块正文保持；干净 `80e084c` 完整 Windows 门禁 33/0/1（Linux smoke 跳过），
  默认 Rust 1214/QA 1295 各 5 ignored，两图不累加，前端 81 文件/1403 passed。
  领域/新增合同在 QA 总数内。下一视频 head 尚未来时的
  消费等待和不对齐 CFR slot 的分段映射仍需独立回归；设备/其它宿主/当前 CI/安装器/
  多屏未验，桌面继续停止，本 SHA release 未构建。
  （需求：`REC-AV-GAP-DRAIN-01`；见 `docs/superpowers/specs/2026-10-02-recording-av-gap-drain.md`）

### 2026-10-02 首视频帧就绪后启动 Windows 音频

- 修复视频已初始化但尚无有效首帧时，双轨录屏因提前采集音频而耗尽一秒 PCM 队列的问题。
  视频首帧入队后才释放音频；Windows WASAPI 延后激活，混音使用实际 PCM 下界，
  准备中控制不会阻塞等待，立即首帧保留原暂停合同。预算与时钟不扩大或替换。
  合成源已观察实际 `Pipeline(Backpressure)`，最终同字节三项原实现全部失败，修复后通过；
  新十八项和原录屏领域三百零一项，共 319 passed，原四个测试模块正文保持。
  干净 `2dccc43` 完整 Windows 门禁 33 passed / 0 failed / 1 Linux smoke skipped；
  Rust 默认 1214/录屏 QA 1285 各 5 ignored，两图重叠，前端 81 文件/1403 passed。
  本 SHA 未构建 release/安装器。首帧之后长期无新视频帧的消费阻塞，
  提前 Stop 的受控 writer 尾段三十二包问题已由后续 `REC-AV-GAP-DRAIN-01` 修复；
  下一视频 head 尚未来时的消费等待仍未完成。
  当前 SHA CI、其它宿主/真实设备/安装器/多屏未验，桌面保持停止。
  （需求：`REC-FIRST-FRAME-AUDIO-01`；见 `docs/superpowers/specs/2026-10-02-recording-first-frame-audio.md`）

### 2026-10-02 双轨录屏在初始化完成后释放采集

- 修复音频 worker 在视频 factory 仍初始化时已轮询并向有界 PCM 队列提交数据的问题。
  两个 source 都在各自采集线程准备好后才释放采集；等待期间通道断开或 Drop/Stop 可取消，
  运行期 PCM 上限、共享时钟、平台 constructor 和原单轨行为保持。
  原三项 AV 通过、新三项红后同六项绿；补充八项 worker 释放/取消合同，录屏领域 301 passed。
  干净 `1c66112` 完整 Windows 门禁 33/0/1，默认 Rust 1201、QA 1267，各 5 ignored，
  前端 81/1403；隔离 unsigned/unbundled QA release 编译及实际 payload 核对通过。
  panic 回归只覆盖 unwind 配置；首视频帧暖机仍需独立审查，不计为本轮解决。
  受控延迟不等于真实设备失败，原生缓存/首包、其它宿主/当前 CI、
  安装与设备/多屏仍未验，桌面保持停止。
  （需求：`REC-AV-STARTUP-GATE-01`；见 `docs/superpowers/specs/2026-10-02-recording-av-startup-gate.md`）

### 2026-10-02 Windows QA 发现已发布运行库家族

- 修复 QA 准备脚本只查 VC143 而拒绝受控 VC145 SDK 布局的问题；按数字版本选择已发布
  v14 的最新兼容 desktop x64 CRT，拒绝最新版本歧义与不可信文件，不安静回退。
  原完整版本/签名/架构/哈希/依赖校验保留，清单记录实际家族；原五十项未改。
  原入口新 24 项为 12/12，修复同组通过；补齐目录标签后新增三十项/原五十项共 80 passed。
  干净 `ae2fdb6` 完整 Windows 门禁 33/0/1，前端 81 文件/1403 passed；现有真实 VC143
  十份签名 DLL、隔离 unsigned/unbundled QA 编译和实际 payload 哈希通过，默认产物保持。
  文件/夹具/构建不计为桌面验收；真实 VS 2026、当前 SHA CI、安装器/无 CRT 启动、
  Windows 10/多屏仍未验证，桌面保持停止。见 `docs/reviews/2026-10-02-windows-qa-crt-discovery-review.md`。
  （需求：`WIN-QA-CRT-DISCOVERY-01`；见 `docs/superpowers/specs/2026-10-02-windows-qa-crt-discovery.md`）

### 2026-10-02 Windows 录屏 QA 携带应用本地运行库

- 修复 Windows 录屏 QA 导入 MSVCP140.dll 而原包未部署 CRT 的缺口。准备已有 SDK 的
  Microsoft 签名 x64 release 运行库，显式 QA resources 与 target 目录隔离默认构建；
  上传前检查真实 EXE/同目录文件、哈希和 direct/delay import 递归闭包。
  完整版本不早于所选 toolset；受控版本红 47/3、修复绿 50，原测试未改。
  干净 5d900ca 完整 Windows 门禁 exit 0，33/0/1（Linux skip），默认 Rust 1193/QA 1256
  各 5 ignored、不累加，前端 80/1373；新五十项在内。unsigned/unbundled QA 编译与
  十份实际 DLL、十七份基础许可证和默认产物保持核对，文件/构建数量不计测试通过。
  当前 SHA CI、安装器、无 CRT Windows 10/11 实际启动及多屏仍未验证，桌面停止。
  （需求：`WIN-QA-CRT-01`；见 `docs/superpowers/specs/2026-10-02-windows-qa-crt-deployment.md`）

### 2026-10-02 Windows 自动粘贴部分按键失败清理

- 修复 V Click 部分失败后未显式释放 V 的缺口。Windows 失败/展开补充有界清理，
  正常 Click 顺序保持；主要错误及 copy-only 保留，清理失败追加 detail，不保证持续
  系统阻塞已解除。原协议提取红 10/6（旧六项通过），模型残留/释放尝试缺口复现，
  同十项原字节绿 16；原实现与关联文件保持，受控模型不代替实际按键/系统验收。
  干净 f5ad5da 完整 Windows 默认/QA 门禁 exit 0，30/0/1（Linux skip），默认 Rust
  1193/QA Rust 1256（各 5 ignored，不累加），新十项在各图内；前端 79/1323。
  实际系统/其它宿主/当前 SHA CI 未验，安装包未更新，桌面停止。
  （需求：`WIN-PASTE-CLEANUP-01`；见 `docs/superpowers/specs/2026-10-02-windows-paste-key-cleanup.md`）

### 2026-10-02 Windows 富文本与替代文本共用一次剪贴板打开

- 修复两次读取之间外部复制使 HTML/text 混配的问题。Windows 配对读取共用原 guard，
  原单格式解码、失败回退、其它平台及抑制/重试保持。原协议提取红基线 27/4（旧 23
  通过），混配及临时 SQLite 缺口复现；修正夹具借用后同组原协议仍 27/4、修复绿 31。
  guard 七项/原 parser 九项共 16 及 vendor lint 通过；受控模型不证明实际系统锁/并发复制。
  干净 b541e87 完整 Windows 默认/QA 门禁 exit 0，30/0/1（Linux skip），默认 Rust
  1183/QA Rust 1246（各 5 ignored，不累加），新八项在各图内；独立剪贴板 31 项，
  前端 79/1323。实际系统/其它宿主/当前 SHA CI 未验，安装包未更新，桌面停止。
  （需求：`WIN-CLIP-SNAPSHOT-01`；见 `docs/superpowers/specs/2026-10-02-windows-clipboard-snapshot.md`）

### 2026-10-02 共用快捷键继承实际注册结果

- 修复旧重复配置的共用键在首次注册失败后仍被记为成功的问题。按 ID 继承实际结果，
  全失败返回错误，部分成功/优先级和用户保存判重保持。提取原执行协议红基线 9/6，
  旧五项全绿，五次返回成功及一次动作成功的错误归因复现；同十项原字节修复后通过，
  含旧五项共 15 passed。受控回调不证明真实系统冲突或 UI；原合同/关联文件核对。
  干净 0f793c9 完整 Windows 默认/QA 门禁 child/终端 exit 0，30 passed / 0 failed /
  1 Linux smoke skipped。默认 Rust 1175、QA Rust 1238（各 5 ignored，重叠不累加），
  新十项/旧五项各图通过；前端 79/1323。真实系统/其它宿主/当前 SHA CI 留未验，
  安装包未更新，桌面操控停止。
  （需求：`WIN-SHORTCUT-SHARED-01`；见 `docs/superpowers/specs/2026-10-02-windows-shortcut-shared.md`）

### 2026-10-02 结果库退休加载不再通知窗口就绪

- 修复结果库卸载或 effect 被取代后，迟到的列表完成仍调用窗口就绪的问题。每次 effect
  使用独立退休标记，cleanup 后不再 ready；当前正常加载/失败重试页仍通知一次，ready
  拒绝处理保持。原组件 jsdom 红基线 35 passed / 5 failed（旧 32 全绿），四次旧 ready
  调用与一次 StrictMode 两次 ready 已复现；同八项原字节修复后通过，共 40 passed。
  干净 1907809 完整 Windows 默认/QA 门禁确认原生子进程 exit 0，30 passed / 0 failed /
  1 Linux smoke skipped。默认 Rust 1165、QA Rust 1228（各 5 ignored，重叠不累加，无新
  Rust 用例）；前端 79 文件 / 1323 passed，新八项在总数内；源码/原始日志/发现清单和
  干净检出核对。调用是服务替身，未观察真实 show/focus 或发布包 effect 重放。
  真实窗口/其它宿主/当前 SHA CI 未验，安装包未更新，桌面操控停止。
  （需求：`REC-LIBRARY-READY-01`；见 `docs/superpowers/specs/2026-10-02-recording-library-ready.md`）

### 2026-10-02 录屏播放准备响应的组件生命周期

- 修复播放准备响应在卸载后不释放租约、关闭预览后重开播放器的问题。准备绑定独立请求身份，
  卸载/服务清理/预览关闭退休旧请求；迟到成功通过原服务释放，迟到失败不改新请求状态。
  服务重置允许新请求，关闭预览保留其它导出的 busy；普通失败、URL 错误和已显示租约释放
  保持。原组件 jsdom 红基线 27 passed / 5 failed：三项释放调用为零、一次播放器重开、
  一次旧 busy 阻塞新请求（未执行到旧拒绝）。同八项原字节修复后通过，含旧 24 项共 32 passed。
  干净 ba26a83 完整 Windows 默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed /
  1 Linux smoke skipped，默认 Rust 1165/QA Rust 1228（各 5 ignored，重叠不累加），没有
  新增 Rust 用例；前端 78 文件 / 1315 passed，新八项在前端总数内，测试发现/源码/原始
  日志与干净检出核对。jsdom/API 替身不证明真实后端撤销、窗口重建或 WebView 解码。
  真实桌面/其它宿主/当前 SHA CI 未验，安装包未更新，桌面操控停止。
  （需求：`REC-PLAYBACK-LIFECYCLE-01`；补齐 `PX-REC-PLAYBACK-01` / 4–5；见 `docs/superpowers/specs/2026-10-02-recording-playback-lifecycle.md`）

### 2026-10-02 撤销尚在准备中的录屏播放租约

- 修复会话撤销只移除已签发租约、排队的播放准备仍可签发的问题。准备在后台任务前绑定
  会话身份，哈希取消检查与最终签发核对该身份；同会话撤销后旧准备失效，新准备可用，
  其它会话保持。跟踪条目在最后一个准备释放时回收，无历史会话墓碑。原生产管理器 MSVC
  红基线 7 passed / 4 failed，四项实际返回 Ok 租约；六项同组用例与两项生命周期/所有权
  新测试修复后通过，旧五项协议断言保持，共 13 passed。干净 6944b68 完整 Windows
  默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed / 1 Linux smoke skipped；
  默认 Rust 1165、QA Rust 1228（各 5 ignored，两图重叠不累加），新增八项与旧媒体
  五项在各图总数内；前端 77 文件 / 1307 passed。源码/原始日志与干净检出核对。
  文件/线程夹具不是实际 WebM 播放、删除/合并或 Tauri IPC 证据；哈希中间撤销时序、真实
  桌面/设备、其它宿主与当前 SHA CI 未验，安装包未更新，桌面操作停止。
  （需求：`REC-MEDIA-REVOKE-01`，补齐 `PX-REC-PLAYBACK-01` / 4；见 `docs/superpowers/specs/2026-10-02-recording-media-revoke.md`）

### 2026-10-02 Windows 录屏导出同文件别名保护

- 修复 Windows 录屏导出只按路径文本检查同一文件的问题。使用源/目标句柄的卷号和完整
  128 位 FileId，在临时复制前拒绝同文件别名；新目标和不同已有目标保持原导出协议。
  原生产函数 MSVC 红基线 2 passed / 4 failed：三类别名迟至替换时报 OS error 5，硬链接
  返回成功，不能声称三者已成功覆盖源文件。同组六项修复后通过，新测试字节保持；既有
  哈希/替换测试和一项真实无效句柄错误测试通过。干净 69cf0b4 完整 Windows 默认/QA 门禁
  确认原生子进程 exit 0：30 passed / 0 failed / 1 Linux smoke skipped。默认 Rust 1157、
  QA Rust 1220（各 5 ignored，重叠不累加），新增六项与错误一项在各图总数内；前端
  77 文件 / 1307 passed。源码/原始日志与干净检出核对。
  本机文件夹具不证明媒体可播放；桌面对话框、其它文件系统/网络盘/权限与外部进程竞态、
  当前 SHA CI/其它宿主未验，桌面操作停止，录屏默认门控不变。
  （需求：`WIN-EXPORT-IDENTITY-01`；见 `docs/superpowers/specs/2026-10-02-windows-export-identity.md`）

### 2026-10-02 录屏合并与删除会话互斥

- 修复结果库删除没有参与恢复合并所有权的问题。VP9/QA 构建在原子 registry 内协调同会话
  合并/删除；删除 guard 覆盖播放撤销、缓存清理和文件操作，冲突提前返回 Busy，成功、错误
  和 panic 都释放所有权，其它会话删除与既有全局单合并限制保持。默认构建删除路径不变。
  提取原删除 worker 协议的 MSVC 红基线 3 passed / 3 failed，其中实际删除了合并 owner
  持有期间的生产 VP9 分段/清单；同组六项修复后通过，新测试字节保持，既有单槽测试通过。
  干净 0321355 完整 Windows 默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed /
  1 Linux smoke skipped。默认 Rust 1150、QA Rust 1213（各 5 ignored，重叠不累加），新增六项
  只包含在 QA 总数内；前端 77 文件 / 1307 passed。真实窗口重开/录屏/强杀/播放、其它宿主
  和当前 SHA CI 未验，桌面操作停止，录屏默认门控不变。
  （需求：`REC-DELETE-OWNER-01`；见 `docs/superpowers/specs/2026-10-02-recording-delete-owner.md`）

### 2026-10-02 录屏控制窗启动回滚结算

- 修复录屏控制窗准备失败回滚忽略销毁请求错误、仍将关闭结算为成功的问题。回滚与普通关闭
  共用请求返回结果结算；请求失败保留既有隔离并阻止替换，成功和过时 session/caller 行为保持，
  记录次要清理错误并保留原启动错误。提取原回滚协议 MSVC 红基线 22 passed / 2 failed，
  旧十七项全绿，新七项为 5 passed / 2 failed；同组二十四项修复后通过，新测试字节保持。
  干净 a52ecaa 完整 Windows 默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed /
  1 Linux smoke skipped。默认 Rust 1150、QA Rust 1207（各 5 ignored，重叠不累加），新增七项
  每图在总数内；前端 77 文件 / 1307 passed。请求发送成功不能证明原生窗口已销毁；真实请求
  失败/窗口销毁/捕获排除像素、设备/停止/恢复、多屏、当前 SHA CI 与其它宿主未验，
  录屏默认门控不变，桌面操作停止。
  （需求：`WIN-CONTROL-ROLLBACK-01`；见 `docs/superpowers/specs/2026-10-02-windows-control-rollback.md`）

### 2026-10-02 主窗口保存位置优先于后备查询

- 修复已有有效保存位置时仍执行后备显示器查询、后备错误阻止显示的问题。只在没有保存目标
  时查询后备；保存查询与必要后备的原错误、物理位置、尺寸/工作区钳位、显示和焦点路径保持。
  提取旧生产求值协议的 MSVC 红基线 11 passed / 2 failed，其中既有七项通过、新增六项为
  4 passed / 2 failed；同组十三项修复后通过，新测试原始字节保持。干净 c9d5512 完整 Windows
  默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed / 1 Linux smoke skipped。默认 Rust
  1143、QA Rust 1200（各 5 ignored，重叠不累加），新增六项每图在总数内；前端 77 文件 /
  1307 passed。真实窗口/原生查询错误、多屏/DPI、其它宿主和当前 SHA CI 未验，桌面操作停止。
  （需求：`WIN-MAIN-TARGET-01`；见 `docs/superpowers/specs/2026-10-02-windows-main-window-target.md`）

### 2026-10-02 Windows WGC 帧桥启动回滚

- 修复 WGC 启动失败在完整帧源建立前丢弃桥接线程句柄的问题。线程 owner 在错误和销毁时
  取消并 join；真实帧循环以有界接收观察取消，不依赖外部 sender 全部释放，正常销毁先取消
  再执行原生 stop/drop。原启动错误、成功转移、帧/单调时间戳和暂停恢复合同保持。
  提取旧生产所有权/接收协议红基线 3 passed / 4 failed，同一七项 MSVC 真实线程合同全绿。
  干净源码 7922457 完整 Windows 默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed /
  1 Linux smoke skipped。默认 Rust 1137、QA Rust 1194（各 5 ignored，重叠不累加），新增七项
  每图在总数内；前端 77 文件 / 1307 passed。真实 WGC/原生 Close 时限与系统释放、设备/硬件
  矩阵、当前 SHA CI 及其它宿主未验。vendor 和 feature 默认值未改，桌面操作保持停止。
  （需求：`WIN-WGC-BRIDGE-ROLLBACK-01`；见 `docs/superpowers/specs/2026-10-02-windows-wgc-bridge-rollback.md`）

### 2026-10-02 Windows Pin 实时渲染 DPI

- 修复 Windows 图片 Pin 跨屏或 DPI 改变后仍按创建时比例选择最近邻滤镜的问题。首读绑定
  调用者自己的原生 Pin 窗口，先订阅 scale 事件，迟到查询不覆盖新事件；未知/无效/失败时
  使用 auto。实时比例独立于 payload 与用户状态，源像素、CSS 尺寸、zoom 和 GTK 补偿保持。
  原 App 的十二项回归红基线 2 passed / 10 failed，修复后同组十二项、三项 facade 适配器、
  六项 MSVC 调用者/数值读取合同通过；定向前端共 74 项及 TypeScript 检查通过。
  干净源码 e339042 完整 Windows 默认/QA 门禁确认原生子进程 exit 0：30 passed / 0 failed /
  1 Linux smoke skipped；默认 Rust 1130、QA Rust 1187（各 5 ignored，重叠不累加），新增六项
  各自在总数内。前端 77 文件 / 1307 passed。真实 WebView2 成像/DPI 事件、多屏/Windows 10、
  当前 SHA CI 和其它宿主未验。未新增 core 窗口权限。
  （需求：`WIN-PIN-LIVE-DPI-01`；见 `docs/superpowers/specs/2026-10-02-windows-pin-live-dpi.md`）

### 2026-10-02 Windows Pin 工作区与工具条几何

- 修复混合 DPI 保存工作区用全局逻辑点选错屏、恢复后丢失目标屏和工具条可见区域计算偏移。
  保存位置/参考工作区采用同一原生 owner，恢复将目标工作区/DPI/物理 anchor 保留到创建与
  reveal；工具条按真实客户区和物理工作区求交，最后按窗口 DPI 输出局部 CSS。未知安全回退，
  保持旧存储字段、正常旧记录相对位置和展示状态，不重写旧数据。提取旧生产协议红基线
  1 passed / 15 failed，同组十六项 MSVC 离线回归通过。干净源码 4a58101 完整默认/录屏 QA 门禁
  确认原生子进程 exit 0：30 passed / 0 failed / 1 Linux smoke skipped；默认 Rust 1124、QA Rust 1181
  （各 5 ignored，重叠不累加），前端 75 文件 / 1292 passed，十六项包含在各 Rust 总数。旧错误来源
  无法可靠反推；真实窗口/DPI/热插拔、多屏/Windows 10、WGC、新 SHA CI 与其它宿主仍未验。
  （需求：`WIN-PIN-WORKAREA-01`；见 `docs/superpowers/specs/2026-10-02-windows-pin-workarea.md`）

### 2026-10-02 Windows 图片 Pin 物理来源

- 修复混合 DPI 截图/长截图和复制后历史图片 Pin 用全局逻辑点猜显示器、显示时再次换算位置的问题。
  后端按绑定冻结帧的实际 crop 与 signed union offset 保留私有物理来源，前端不能伪造；按源屏
  和实际 PNG 像素规划尺寸，创建/reveal 使用同一物理请求，Windows resize 不重复提交逻辑点。
  原屏失去或来源未知时按光标/主屏创建。旧生产输出及提取的旧布局/请求协议红基线 3 passed /
  15 failed，同组十八项 MSVC 离线回归通过。干净源码 888127a 完整默认/录屏 QA 门禁确认子进程
  exit 0：30 passed / 0 failed / 1 Linux smoke skipped；默认 Rust 1108、QA Rust 1165（各 5 ignored，
  重叠不累加），前端 75 文件 / 1292 passed；十八项包含在各 Rust 总数。真实窗口/DPI 热插拔、
  Windows 10/多屏、存量工作区迁移、工具条交集、WGC、新 SHA CI 和其它宿主仍未验。
  （需求：`WIN-PIN-ORIGIN-01`；见 `docs/superpowers/specs/2026-10-01-windows-pin-physical-origin.md`）

### 2026-10-01 Windows 冻结显示器物理边界

- 修复截图逻辑原点取整后反算物理坐标的一像素误差，以及覆盖层/长截图 guide 使用逻辑
  位置提示造成的多屏歧义。原始 Windows xcap 物理边界随冻结帧保留；窗口请求直接使用
  PhysicalPosition/PhysicalSize，光标归属、窗口速选和长截图滚动点使用同一边界，重捕获
  拒绝物理位置漂移。缺失/不匹配/空/溢出边界不猜测；其它平台定位和 Pin 来源 IPC 保持。
  MSVC 实际旧算法红基线 1 passed / 15 failed，同一十六项离线回归修复后通过。首次完整门禁
  28 passed / 2 failed 为夹具严格 lint，原日志保留；修正后干净源码 2f0e225 完整 Windows
  默认/QA 门禁确认子进程 exit 0：30 passed / 0 failed / 1 skipped（Linux smoke）。默认 Rust
  1090、QA Rust 1147（各 5 ignored，重叠不累加），前端 1292 passed；十六项包含在各 Rust 总数。
  真实窗口/DPI 事件、Windows 10/多屏、Pin/WGC 原点身份、新 SHA CI 和其它宿主仍未验。
  （需求：`WIN-NATIVE-MONITOR-01`；见 `docs/superpowers/specs/2026-10-01-windows-physical-monitor-bounds.md`）

### 2026-10-01 Windows 覆盖层键盘焦点归属

- 修复截图/录屏覆盖层把物理光标直接与逻辑显示器矩形比较，导致缩放双屏选错键盘焦点的问题。
  Windows 按冻结帧各轴比例独立判断归属；正常路径由光标所在屏接键盘，无效/缺失元数据沿用
  第一个就绪覆盖层兜底。旧生产 reveal 的 MSVC 离线红基线 2 passed / 6 failed，八项修复后
  回归通过。干净源码 f577996 完整 Windows 默认/录屏 QA 门禁确认子进程 exit 0：30 passed /
  0 failed / 1 skipped（Linux smoke）；默认 Rust 1074、QA Rust 1131（各 5 ignored，重叠不累加），
  前端 1292 passed；八项新回归包含在两个 Rust 总数。既有双屏夹具补齐两帧几何，保留所有原断言。
  真实 set_focus、建窗位置/原点舍入、多屏、Windows 10、新 SHA CI 与其它宿主仍未验。
  （需求：`WIN-OVERLAY-FOCUS-01`；见 `docs/superpowers/specs/2026-10-01-windows-overlay-focus.md`）

### 2026-10-01 Windows 跨屏窗口速选坐标

- 修复混合 DPI 跨屏窗口用一个显示器比例转换全部候选，造成另一屏可见部分丢失或错位的问题。
  DWM 物理矩形按每块冻结帧的比例转换到局部坐标，再裁剪；保留分数坐标与原 Z 顺序，
  拒绝无效/空帧元数据。实际旧转换协议的 MSVC 离线红基线 2 passed / 6 failed；八项生产入口
  回归通过，包含补充的空像素帧断言。干净源码 78bd83f 完整 Windows 默认/QA 门禁 exit 0：
  30 passed / 0 failed / 1 skipped（Linux smoke）；默认 Rust 1066、QA Rust 1123（各 5 ignored，
  重叠不累加），前端 1292 passed；八项回归均计入两个 Rust 图。首次包装器未取到子进程
  退出码，原记录保留且不计通过；修正捕获并验证退出 0/17 后，同 SHA 完整重跑通过。
  真实双屏/混合 DPI/负坐标、覆盖层定位、新 SHA CI、其它宿主与桌面仍未验；不代表 W04 完成。
  （需求：`WIN-WINDOW-SCALE-01`；见 `docs/superpowers/specs/2026-10-01-windows-window-candidate-scaling.md`）

### 2026-10-01 Windows 构建号读取内存边界

- 修复截图依赖读取 Windows 构建号时把返回字节数用作 u16 向量长度的问题，改用已初始化的
  有界缓冲区；仅解析成功返回范围，保留查询/文本错误返回 0 的行为与版本阈值。
  八项生产入口离线回归通过；安全旧单位协议辅助模型 4 passed / 4 failed，未运行旧未定义行为。
  原始字节正例与三个独立篡改负例通过。bb38cc6 完整 Windows 默认/QA 门禁 exit 0：30 passed /
  0 failed / 1 skipped（Linux smoke）；默认 Rust 1058、QA Rust 1115（各 5 ignored，重叠不累加），
  前端 1292 passed。八项在独立 vendor Cargo 图通过，不计入应用 Rust 总数；严格 clippy 通过。
  首次 8c6fbfe 因遗留导入严格 lint 失败，29 passed / 1 failed，原日志保留，修正后重跑通过。
  真实注册表、截图/录屏、桌面、新 SHA CI 和其它宿主仍未验。
  （需求：`WIN-REGISTRY-BUFFER-01`；见 `docs/superpowers/specs/2026-10-01-windows-registry-buffer.md`）

### 2026-10-01 Windows WGC 初始化失败回滚

- WGC frame pool 创建后即由临时 guard 持有，注册回调或创建 session 失败时先尝试 Close；
  成功才移交完整 runtime，关闭错误仅记录且保留原初始化错误。复用锁定 scopeguard，
  不改回调、光标、通道及正常 Stop/Drop；其它平台不变。
  离线原协议 1 passed / 3 failed，修复后四项通过；原始字节正例与三个文件篡改负例通过，
  61d6823 完整 Windows 默认/QA 门禁 exit 0，29 passed / 0 failed / 1 skipped（Linux smoke）。
  默认 Rust 1058、QA Rust 1115（各 5 ignored，重叠不累加），前端 1292 passed；四项初始化
  与既有六项关闭合同在独立 vendor Cargo 图通过，不计入应用 Rust 总数，严格 clippy 通过。
  未调用真实 WinRT Close 或复现系统泄漏；真实 API 失败、最终释放、新 SHA CI 与桌面未验。
  （需求：`WIN-WGC-INIT-ROLLBACK-01`；见 `docs/superpowers/specs/2026-10-01-windows-wgc-init-rollback.md`）

### 2026-10-01 双轨录屏桥接线程异常回收

- 视频桥接线程 panic 后仍等待音频桥接线程退出，再返回既有 BridgePanicked；两条线程正常
  时保留原编码结果。避免 join 的布尔短路使音频 handle 被丢弃、owner 提前结束。
  MSVC 真实受控线程红基线 2 passed / 2 failed，修复后四项正常/单侧/双侧 panic 回归通过；
  091b5cb 完整 Windows 默认/录屏 QA 门禁 exit 0，28 passed / 0 failed / 1 skipped（Linux smoke）。
  默认 Rust 1058、QA Rust 1115（各 5 ignored，重叠不累加），前端 1292 passed；四项新回归
  包含在 QA 总数，默认图不编译该模块。既有 worker 合并/中止集成测试及严格 clippy 通过。
  录屏仍为非默认 feature，媒体与 journal 行为未改。
  未观察真实设备 panic；共享 Linux/macOS 原生图、新 SHA CI 和桌面录屏仍未验。
  （需求：`REC-AV-BRIDGE-JOIN-01`；见 `docs/superpowers/specs/2026-10-01-windows-av-bridge-join.md`）

### 2026-10-01 Windows WGC 部分关闭失败清理

- Windows WGC 分别记录 session / frame pool 的成功关闭；session 失败也尝试 pool，后续
  Close / Drop 只重试失败资源，不把提前置位当成清理完成。保留首次 session 错误和成功幂等。
  原控制协议离线红基线 1 passed / 5 failed，修复后六项通过；vendor 原始字节正校验和三个
  文件篡改负例通过。03b4cb8 完整 Windows 默认/录屏 QA 门禁 exit 0，28 passed / 0 failed /
  1 skipped（Linux smoke）；默认 Rust 1058、QA Rust 1111（各 5 ignored，重叠不累加），
  前端 1292 passed；六项 WGC 在独立 vendor Cargo 图通过，不计入应用 Rust 总数。
  含测试的 vendor 严格 clippy 通过；捕获光标、回调和其它平台路径未改。
  未执行真实 Close 或观察系统泄漏；持续原生失败、桌面录屏、Windows 10 和新 SHA CI 未验。
  （需求：`WIN-WGC-CLOSE-01`；见 `docs/superpowers/specs/2026-10-01-windows-wgc-close-retry.md`）

### 2026-10-01 Windows 录屏音频停止尾部保留

- 非默认 Windows 录屏 QA 正常 Stop 先停止 WASAPI，按 endpoint 实际容量排空尾包，再重置；
  保留已复制 PCM，通过现有 worker/mixer 在时间线封尾前提交，避免尾音被清空替成静音。
  Pause / Drop 继续清空旧样本，排空超限或设备/读取/释放错误继续中止会话。
  旧控制协议离线红基线 9 passed / 4 failed，修复后 13 项音频合同在两个真实 Cargo 图通过。
  源码 a463c3b 的完整 Windows 默认/录屏 QA 本机门禁 exit 0，27 passed / 0 failed /
  1 skipped（Linux smoke）；默认 Rust 1058、QA Rust 1111（各 5 ignored，重叠不累加），
  前端 1292 passed。WASAPI API 图 check/clippy 通过，音频合同计入 Rust 总数。
  没有创建真实音频设备或录屏；系统声、麦克风、混音、设备拔出、Windows 10 与新 SHA CI 未验。
  （需求：`WIN-WASAPI-STOP-TAIL-01`；见 `docs/superpowers/specs/2026-10-01-windows-wasapi-stop-tail.md`）

### 2026-10-01 Windows 自动粘贴输入前目标复核

- Windows 在激活/等待和输入后端初始化后、首次粘贴按键前再次核对窗口、PID 和前台目标；
  目标销毁/所有者变化或焦点切换时保持复制状态并返回既有结构化降级，不再次抢焦点。
  同一生产入口的离线故障注入先 2 passed / 4 failed，修复后六项通过；源码 14bf616 的完整
  Windows 默认/录屏 QA 本机门禁 exit 0，27 passed / 0 failed / 1 skipped（Linux smoke）。
  默认 Rust 1052、QA Rust 1105（各 5 ignored，重叠不累加）、前端 1292 passed。
  没有实际系统按键或错误粘贴复现；最后复核与 SendInput 间的系统竞争、真实用户接管、
  新 SHA CI 和共享初始化入口的 macOS 原生图仍未验。
  （需求：`WIN-PASTE-RECHECK-01`；见 `docs/superpowers/specs/2026-10-01-windows-paste-input-recheck.md`）

### 2026-10-01 Windows DIBV5 像素偏移修复

- Windows DIBV5 读取借用原字节，只补 14 字节 BMP 文件头和显式像素偏移，避免锁定解码器
  多跳 12 字节造成小图读取失败，或把尾部数据误解为像素。原 Chrome/Firefox 夹具与完整像素
  断言保留；新顶/底向、尾部和颜色表夹具红基线 2 passed / 2 failed，修复后五项 DIB 与三项
  文件视图合同通过，连同图片预算和富文本共 24 项 Windows 离线合同通过。
  25fb5d7 完整 Windows 默认/录屏 QA 门禁 exit 0，27 passed / 0 failed / 1 skipped（Linux smoke）；
  新 SHA CI、真实 Chrome/Firefox/Office 互操作未验。
  未访问系统剪贴板或改变依赖版本，不将历史失败改写成通过。
  （需求：`WIN-DIBV5-PIXEL-01`；见 `docs/superpowers/specs/2026-10-01-windows-dibv5-pixel-offset.md`）

### 2026-10-01 Windows 剪贴板图片解码前预算修复

- Windows PNG / CF_DIBV5 在整图像素分配前执行已有的单边 16,384 / 40,000,000 像素限制，
  超限和零尺寸返回格式错误；PNG 构造阶段也限制单边尺寸。合法 4K / 8K 和精确预算边界
  有元数据合同，小 8/16-bit PNG 保持像素与透明度。四字节故障注入旧路径 3 passed / 2 failed，
  修复后七项预算合同通过；531d791 完整 Windows 默认/录屏 QA 门禁 exit 0，25 passed /
  0 failed / 1 skipped（Linux smoke）。新 SHA CI 和真实图片互操作未验。
  当时扩展组 9 passed / 1 failed；上游 Chrome DIB 夹具在该修复前后均失败，W22 后由上节独立修复，
  未改原测试或将它计为通过。该修复不是整个进程或编码剪贴板数据的内存上限。
  （需求：`WIN-CLIP-IMAGE-BUDGET-01`；见 `docs/superpowers/specs/2026-10-01-windows-image-decode-budget.md`）

### 2026-10-01 Windows 富文本剪贴板片段边界修复

- Windows 富文本读取先取得实际字节，再安全校验 CF_HTML 片段偏移，关闭锁定依赖中可能越界读取
  的调用路径；畸形偏移、字段缺失、数字溢出和 UTF-8 字符切断返回格式错误，既有回退保留。
  合法 Unicode 片段、零填充和三种头行换行有离线回归；旧校验 2 passed / 7 failed，修复后九项通过。
  50b7778 完整 Windows 默认/录屏 QA 门禁 exit 0，24 passed / 0 failed / 1 skipped（Linux smoke），
  包含实际执行的九项依赖库回归。Windows Native CI 已添加同一定向入口，远程新 SHA CI 尚未运行，
  真实富文本互操作待验。
  未执行越界复制或写系统剪贴板，不声称已观察到可利用泄漏；其他平台回归及分配预算另验。
  （需求：`WIN-CF-HTML-01`；见 `docs/superpowers/specs/2026-10-01-windows-cf-html-bounds.md`）

### 2026-10-01 自动长截图失败时光标恢复修复

- 自动长截图提前失败后的清理再次查询指针，仅当仍在自动目标点的既有容差内才恢复原位置；
  用户已移动或当前位置查询失败时不再盲目拉回光标。Windows 同一生产 guard 的故障注入先失败
  后通过，八项定向合同通过；d8dff80 完整 Windows 默认/录屏 QA 门禁 exit 0，23 passed / 0 failed /
  1 skipped（Linux smoke）。新 SHA 原生 CI、真实桌面接管与最后查询/移动间的输入竞争尚未验证。
  共享原生路径涉及 X11/macOS，其原生编译和真机回归保留未完成；Wayland Portal 路径未修改。
  （需求：`WIN-LONGSHOT-CURSOR-01`；见 `docs/superpowers/specs/2026-10-01-windows-longshot-cursor-restore.md`）

### 2026-10-01 私有文件写入权限顺序修复

- 私有文件在写入或截断之前准备权限，避免新文件权限设置失败时内容已经落盘；已有文件准备
  失败时保留原文，成功覆盖仍清除旧尾部、同步数据并校正最终权限。Windows 本机故障注入先失败
  后通过；f788b1f 的完整默认及录屏 QA 门禁 exit 0，23 passed / 0 failed / 1 skipped（Linux smoke），
  前端 1292 项通过。生产调用通常已保护父目录，本记录不声称发生跨账户泄漏。
  创建瞬间空文件的 DACL、路径竞争、跨账户桌面及新 SHA 原生 CI 仍未验证。
  （需求：`WIN-PRIVATE-WRITE-01`；见 `docs/superpowers/specs/2026-10-01-windows-private-write-order.md`）

### 2026-10-01 小图 Pin 工具栏裁切修复

- 为小图及缩小后的贴图窗口预留完整工具栏高度，同步前端首帧尺寸兜底，避免保存、复制与关闭
  按钮被窗口底部裁切；内容尺寸和原始贴图偏移保持既有规则。Windows 11 单屏 125% DPI 的
  旧 QA 包已复现，真实 CSS 与原生窗口高度合同先失败后通过。7aa6cf6 的 Windows 本机完整
  默认及录屏 QA 门禁 exit 0，23 passed / 0 failed / 1 skipped（Linux smoke），前端 1292 项通过。
  用户要求停止桌面操作，修复后桌面复测、新 SHA 原生 CI、Windows 10 与双屏仍未验证；
  当前安装包仍为旧源码，后继文档提交不冒称已验证 SHA。
  （需求：`WIN-PIN-TOOLBAR-01`；见 `docs/superpowers/specs/2026-10-01-windows-pin-toolbar-height.md`）

### 2026-10-01 Windows PowerShell 门禁兼容修复

- 修复 Windows PowerShell 5.1 改写 Node 命令内嵌引号，误报版本不足并阻止原生门禁的问题。
  版本改由 Node 输出、PowerShell 比较，保留最低版本门槛和命令失败检查；增加真实原生命令
  传输与版本边界合同。旧入口已在 Windows 11 复现；ef78a1f 的完整 Windows 原生及录屏 QA
  门禁 23 passed / 0 failed / 1 skipped（Linux smoke），前端 1291 项通过。文档后继 b2fd247
  同 SHA 三项原生与四项录屏原型 CI 全部通过。
  Windows 浏览器渲染补测未产生截图，不计为通过；39 项桌面验收尚未完成。
  NSIS 安装落盘已核对，MSI、升级与卸载尚未验收。
  用户要求本阶段只测试 Windows，Linux/WSL 门禁未启动；后继文档提交不冒称已验证 SHA。
  （需求：`WIN-PS-GATE-01`）

### 2026-10-01 Windows WebM 构建修复

- 修复 vendored WebM 构建脚本向 MSVC/clang-cl 传入三个被忽略的 GCC 参数产生的告警；
  按实际编译器族保留有效模式，GNU/Clang 参数、libwebm 源码、Opus FFI 和许可证保持既有内容。
  增加来源与原始构建脚本哈希校验。本机 MSVC/clang-cl 六个 C++ 文件重新编译通过；
  Windows 完整录屏 QA 门禁 23 passed、0 failed、1 skipped（Linux smoke）。
  437949b 四项 codec 与 Ubuntu/Windows 原生 CI 通过，macOS 原生的既有 OCR 进程合同失败；
  经用户授权改以独立 OCR 合同修复分支为基线，45769c9 的三项原生与四项录屏原型全部通过，
  相对新基线仍仅六个 WebM 文件；新 SHA 完整 QA workflow 成功，Windows 包来源、哈希与签名
  身份已核对，真实桌面与安装验收仍待执行。
  （需求：`WIN-WEBM-MSVC-01`）

### 2026-10-01 OCR 原生进程合同同步

- 修复取消/回收测试的启动预算竞态：先确认子进程就绪与消费者取消，再由夹具触发输出上限，
  核对 kill/wait 完成后才复用许可。覆盖无延迟与 750 ms 慢启动，并在 macOS 实际查询子进程
  是否已回收；原有 250 ms 超时合同和 OCR 生产预算不变。7982866 的 Ubuntu/macOS 实际合同
  与同 SHA 三平台/四原型完整七项 CI 均通过；Windows 编译图不包含该测试，
  桌面与安装验收仍未执行。（需求：`OCR-PROC-CANCEL-01`）

### 2026-10-01 Windows 原生验证修复

- 修复 Windows 合同测试的文件 URL 路径转换与 CRLF 负例夹具，保留 LF/CRLF 两种格式的
  命令注册与窗口权限校验；补充 PowerShell 原生门禁及 Windows CI 前端与
  Windows/Ubuntu OCR 质量检查。默认和录屏 QA 本机门禁已通过；42e52c0 的三项原生与四项录屏
  原型 CI 均通过，官方 Windows QA 包来源与哈希已核对。Linux 本地完整门禁、Windows 10/11
  桌面、安装升级与更新验收仍未完成；自签名 QA 包不等于发行信任。（需求：`WIN-NATIVE-01`）
- Windows 原生进程与 locale 合同测试使用与实际操作相符的有界超时；保留子进程硬超时及全部
  输出/失败断言。Node 24.21.0 + CRLF 检出的全前端门禁与 42e52c0 Windows CI 通过。
  （需求：`WIN-NATIVE-01`）
- OCR 质量工具的 Windows 诊断目录改为创建时应用当前用户私有 DACL，权限核对失败立即停止；
  已有目录不覆盖。按实际 DACL 的保护位和二进制 ACE 核对权限，兼容 Windows 的等价 SDDL 表示，
  严格拒绝 NULL/缺失 DACL 与额外或不同权限。本机质量合同 33 项通过，42e52c0 Windows DACL
  与 Ubuntu POSIX 权限 CI 回归通过；原生桌面权限验收仍未执行。
  （需求：`WIN-NATIVE-01`）
- 修复 Windows 默认 CRLF 检出导致的 xcap 供应链校验失败：vendor 文本和 Cargo 锁文件固定 LF，
  原始 SHA-256 校验保持不变，并加入 Windows CI。独立 CRLF checkout 的完整前端范围通过，
  字节篡改仍被拒绝，42e52c0 同 SHA CI 通过；原生桌面和安装验收仍未执行。（需求：`WIN-NATIVE-01`）

- 固定浏览器 OCR 语料的 `source.html` 与 `capture.py` 为 LF 检出，避免 Windows 改写
  捕获来源的原始 SHA-256；不重写来源哈希、PNG、字体或捕获记录。质量校验本机通过，
  全新 CRLF clone 的来源哈希通过，追加 LF 仍被拒绝，42e52c0 同 SHA CI 通过。（需求：`WIN-NATIVE-01`）

### 2026-09-12 全应用审查修复

- 追加复审修复数字直选隐藏失败提示、陈旧 tmux 指纹抑制和重复快捷键保存；更新安装改由进程共享，迟到的查询失败不会覆盖完成状态。
- 新增键盘优先的动作启动器，可从托盘或主窗口 `Ctrl/Cmd+K` 打开并搜索截图、复制、翻译、OCR、
  扫码、保存和 Pin。主窗口选中图片或托盘最新图片由后端冻结为窗口独占快照，前端只得到不透明
  引用；OCR 结果可继续翻译或复制，译文可继续复制，后续动作只提交上游句柄而不回传正文。敏感
  图片仅允许本地分析与复制，联网前还会按内容哈希复核当前标记。窗口关闭、跨窗口引用、迟到结果
  和伪造组合都会被拒绝；运行中、取消、空结果和稳定错误均有明确状态。
  （需求：`PX-ACT-01`）
- 录屏增加受门控的可信产品入口：显式启用 VP9 原型且运行于原生 X11 时，托盘可打开独立区域
  录屏选区。录屏覆盖层与普通截图使用不同会话意图、窗口标签和 IPC 权限，只能读取冻结帧、取消
  或按后端固定的 30 fps、光标和 VP9 策略开始；普通截图不能在前端升级为录屏。默认构建及
  Windows、macOS、Wayland 继续隐藏入口，X11 真机画质、性能、控制窗排除和恢复验收仍未完成。
  （需求：`PX-REC-01`）
- 新增录屏结果与恢复库：正常停止后自动打开结果页，完整录屏可导出或在文件管理器中定位；异常
  中断时列出清单已经提交的可恢复分段，可逐段导出、定位或删除。结果页只持有不透明身份，真实
  路径、SHA-256 校验、原子导出和受限删除都留在后端；录屏仍不会自动进入剪贴板历史。独立 WebM
  恢复合并和持久缩略图由后续独立切片补齐。（需求：`PX-REC-01`）
- 录屏结果库增加按需 WebM 预览：完整录屏和异常恢复分段在播放前重新校验清单、长度与 SHA-256，
  然后通过结果窗专属的不透明租约和 2 MiB Range 协议交给内嵌播放器，首个解码帧同时用于按需预览。
  真实路径不会进入 WebView，切换、关闭、删除或窗口销毁会撤销租约；AVI 诊断产物仍只允许导出。
  持久缩略图由后续独立切片补齐，音频仍待后续实现。（需求：`PX-REC-PLAYBACK-01`）
- 异常中断的 VP9/WebM 录屏现在可在结果库恢复为一个完整录屏。后端逐段复核普通文件、长度、
  SHA-256、轨道、尺寸、关键帧、帧数和时间线，再复用原编码 packet 重建 WebM；不拼接容器字节，
  也不重新编码画面。输出沿用清单提交点与原子提升协议，失败或进程中断保留全部已提交分段并可
  重试；AVI 诊断分段不显示恢复入口。该能力仍只随显式 VP9 原型构建提供，其他平台产品入口、
  音频仍未完成。（需求：`PX-REC-MERGE-01`）
- 异常中断的 VP9 + Opus 双轨录屏现在也可从结果库恢复。后端严格校验 schema v2、轨道、时间基、
  packet 顺序、OpusHead、分段统计和尾部裁切；VP9 packet 原样复用，每段 Opus 用独立 decoder
  去除 pre-skip 与尾 padding，再通过一个连续 encoder 重建音轨。失败会保留原 interrupted 清单与
  全部分段供重试；该能力仍只存在于显式录屏音频 QA 构建，默认发布未启用，四平台强杀恢复和长时
  A/V 漂移仍待真机验证。（需求：`PX-REC-AV-MERGE-01`）
- 录屏结果库增加持久首帧缩略图：完整 VP9/WebM 使用最终结果，中断会话使用首个已提交分段；
  卡片只在接近视口时请求，失败保持占位且不影响播放、导出或恢复。后端完整校验清单长度与
  SHA-256，再用受限 WebM 读取器取首关键帧、libvpx 只解一帧，并按录制端相同的 BT.709 limited
  合同生成最长边 320 px PNG。私有缓存以源哈希隔离在录屏目录之外，命中仍校验 PNG，恢复合并
  或删除会话会清理；AVI 与默认构建不生成。（需求：`PX-REC-THUMBNAIL-01`）
- Windows 录屏链增加非默认真机 QA 入口：显式 VP9 源构建可把现有 WGC 帧源、控制窗原生排除、
  暂停/继续/停止和结果/恢复库连成可安装原型；Linux Native QA 包同步启用现有 X11 原型。结构化
  合同覆盖区域录制、控制窗排除、播放/缩略图/导出和强杀恢复，安装包元数据记录实际 feature。
  默认构建、正式 release、Wayland 与 macOS 入口保持关闭，Windows/X11 真机验收仍待执行。
  （需求：`PX-REC-WINDOWS-QA-01`）
- macOS 录屏链增加独立的 12.3+ ScreenCaptureKit QA 构建：控制窗先由 Rust 隐藏创建，再把可信
  `NSWindow.windowNumber` 一次性交给采集 worker；帧源用显示器过滤器只排除该窗口，直接按冻结
  选区输出 BGRA，并以有界回调队列完成暂停、继续和停止。默认 macOS 11 与正式 release 不启用该
  feature；Intel/Apple Silicon 安装包与首次授权、Retina 区域、控制窗排除和资源回收仍需同一 SHA
  的原生 CI 与真机证据。（需求：`PX-REC-MACOS-SCK-01`）
- Wayland 录屏链增加独立 QA 入口：Rust 从本次授权窗导出 xdg-foreign parent 交给 ScreenCast
  Portal，等待期间可取消；系统返回的显示器流复核通过后先隐藏授权窗，再启动 PipeWire 采集。
  录制阶段不显示可能进入画面的浮动控制窗，改由原生托盘暂停、继续和停止。默认/release 构建仍
  关闭录屏，GNOME、KDE 与 wlroots 的授权、混合缩放、光标、性能和回收仍待同一 SHA 真机记录。
  （需求：`PX-REC-WAYLAND-QA-01`）
- 录屏音频第二阶段先建立内部单音轨合同：平台输入必须归一化为 48 kHz mono/stereo PCM，并把
  WASAPI、ScreenCaptureKit 或 PipeWire 原生时间戳映射到显式会话起点；暂停区间会从呈现时间扣除，
  真实空洞保留，重叠和倒退被拒绝。一秒有界队列满时明确失败且不推进时间线，避免静默丢音造成
  A/V 漂移。平台采集、Opus、WebM 音轨和 UI 尚未接入，当前录屏入口仍只录视频。
  （需求：`PX-REC-AUDIO-01`）
- 录屏会话现在只创建一个单调时钟，并把它显式交给 X11、Wayland/PipeWire、Windows WGC、
  macOS AVFoundation 与 ScreenCaptureKit 视频源；暂停、继续、停止和未来音频 PTS 映射由同一
  时间域驱动。首帧等待仍单独计时，现有视频首帧归零和 VP9 文件时间轴不变；双轨 mux epoch、
  平台音频与真机 A/V 漂移验证继续留在后续切片。（需求：`PX-REC-CLOCK-01`）
- 录屏音频增加线程内采集 worker：平台对象由音频线程创建和销毁，可直接使用 session 共享时钟；
  暂停期间停止取块，显式停止才正常封尾，初始化、平台控制、取块、背压和 Drop 异常会中止
  pipeline 并保留已入队 PCM 前缀。默认、VP9 与 Wayland QA 编译图已有自动化保护；后续 Windows
  和 macOS QA 接线见下文，PipeWire 音源仍未接入默认产品。
  （需求：`PX-REC-AUDIO-WORKER-01`）
- Windows 录屏音频增加独立 WASAPI QA source：可选择默认扬声器 loopback 或默认麦克风，并由
  Windows Audio Engine 统一为 48 kHz stereo float；事件驱动 packet 的 QPC 时间戳映射到视频
  共用会话时钟，静音、20 ms 拆块、暂停重置、恢复丢弃旧缓存和停止下界都有明确合同。该 source
  只进入显式 `recording-windows-audio` feature，尚未接录屏 UI、Opus 或 WebM；Windows 真机的
  系统声、麦克风、设备拔出和长时 A/V 漂移仍待 QA。（需求：`PX-REC-WINDOWS-AUDIO-01`）
- 录屏双轨增加共同起点合同：现有视频仍以首个有效帧归零，更早结束的 PCM 被丢弃，跨越首帧的
  PCM 按 48 kHz sample 边界向上裁切，后续音频只做固定平移。视频和音频使用同一暂停边界时会
  保持相同 presentation 坐标；结束报告保留两轨实际时长、领先轨道和偏差，容器时长取较长轨道，
  不静默截断或掩盖漂移。Opus、WebM 双轨、session 接线和真机 A/V QA 仍待后续实现。
  （需求：`PX-REC-AV-EPOCH-01`）
- 录屏音频增加非默认 Opus/WebM 双轨原型：48 kHz mono/stereo PCM 以固定 20 ms 帧编码，
  `OpusHead` 的 pre-skip 直接取自 libopus lookahead；WebM 写入 `CodecDelay`、80 ms
  `SeekPreRoll` 和尾块 `DiscardPadding`，避免截断真实尾音或把补零计入时长。双轨 mux 拒绝跨轨
  时间倒退，四平台原型 CI 会编译并运行真实编码、解码和容器结构合同。平台音源、录屏 session、
  manifest 和 UI 尚未接入，当前产品入口仍只录视频。（需求：`PX-REC-OPUS-WEBM-01`）
- 录屏恢复清单增加严格的双轨 schema v2：只有明确配置 VP9 + Opus 的 journal 才会记录 48 kHz
  音轨、pre-skip、codec delay、seek pre-roll，以及每个分段和最终输出的 Opus packet/真实 PCM
  frame 统计；
  旧纯视频 schema v1 保持可读且不会被静默改写。启动恢复仍按长度和 SHA-256 保留连续有效前缀，
  结果库显示已验证的音轨摘要；该阶段会隔离尚不支持双轨的单轨合并和首帧解析入口。该协议现已
  由后续双轨 session 原型实际写入，首帧缩略图支持见 `PX-REC-AV-THUMBNAIL-01`。
  （需求：`PX-REC-AV-MANIFEST-01`）
- 录屏双轨原型增加完整的可恢复 session：视频与音频 source 共用单调时钟，经容量为一的桥接队列
  交给唯一编码 owner；首视频帧以前的 PCM 会按 sample 裁切，真实空洞补静音，VP9/Opus packet
  通过有界水位重排后同时写入最终 WebM 与周期恢复分段。每段拥有独立 Opus encoder、本地零点和
  边界关键帧；正常停止核对两轨报告后才提交 complete，暂停回滚、启动失败、任一轨异常和 owner
  丢弃都会同步回收线程并留下 interrupted。该交付时仍只在非默认 feature 下供内部原型验证；后续
  Windows 与 macOS QA 接线见下文，Linux 音频 source 仍未接入。（需求：`PX-REC-AV-SESSION-01`）
- Windows 录屏 QA 包现在把 WGC、WASAPI 与可恢复 VP9 + Opus session 接入同一录屏生命周期。
  选区工具条只显示后端声明的无音频、系统声和麦克风模式，默认保持无音频；有声模式共用会话时钟、
  暂停/继续/停止和 generation token。控制窗会探测 worker 提前退出，任一轨失败时同步中止、关闭
  控制窗、释放 Recording gate 并在结果库保留已提交恢复前缀。新的组合 feature
  `recording-windows-av-qa` 仍不进入默认构建或正式 release；双轨异常合并、设备选择、混音、真机
  设备拔出和 30 分钟漂移仍待后续验收。（需求：`PX-REC-WINDOWS-AV-QA-01`）
- macOS 13+ 录屏 QA 包现在可选择 ScreenCaptureKit 系统声，并与选区视频共用现有双轨生命周期、
  Opus/WebM、schema v2 和结果库。原生回调严格核验 48 kHz Float32 PCM，支持 interleaved 与
  non-interleaved 缓冲、mono 上混、100 ms 拆块和原生 PTS 映射；有界队列满或时间线异常会中止
  两轨，避免静默丢音。新的 `recording-macos-av-qa` 仍不进入默认/release 构建；麦克风、混音、
  12.3–12.x 仍只开放无音频；真机权限与 30 分钟漂移仍待验收。（需求：`PX-REC-MACOS-AUDIO-01`）
- macOS 15+ 录屏 QA 包现在可选择 ScreenCaptureKit 系统默认麦克风；后端按系统版本声明能力，
  使用独立 microphone 输出，并在 QA app 中提供麦克风用途说明。麦克风仍复用共享 PTS、48 kHz
  stereo PCM、VP9 + Opus 双轨、暂停/恢复和异常恢复链；非 48 kHz 或异常设备格式会明确中止，
  不按错误速率写入。macOS 13–14 保持只有系统声，12.3–12.x 保持无音频，默认/release 不变；
  权限、外接设备和长时漂移仍待真机验收。（需求：`PX-REC-MACOS-MIC-01`）
- macOS 15+ 麦克风 QA 链现在支持 44.1/48/88.2/96 kHz 等 8–192 kHz 整数原生采样率：48 kHz
  保持 sample 直通，其它采样率在采集 worker 中用固定 Rubato sinc 转成 48 kHz stereo。回调只写
  有界原生 PCM 队列；连续 packet 共用滤波状态，PTS 空洞显式切段，正常 Stop 提交精确尾帧，暂停
  和失败则丢弃旧滤波状态。Rubato 版本、checksum 与双许可证资源均由供应链门禁固定。默认/release
  仍不启用录屏，macOS Intel/Apple Silicon 真机采样率与长时漂移仍待验收。
  （需求：`PX-REC-MACOS-RESAMPLE-01`）
- Linux X11 与 Wayland 录屏 QA 包现在可通过 PipeWire 选择默认系统声或默认麦克风，并接入现有
  共享时钟、VP9 + Opus 双轨、暂停/继续、schema v2、异常恢复和结果库。原生 source 只接受
  48 kHz stereo F32LE FL/FR，以 `SPA_META_Header` PTS 映射时间线；gap 转为等长静音，packet 拆成
  20 ms 块，格式、时间戳、缓冲区或有界队列异常会中止两轨。新的 `recording-linux-av-qa` 只进入
  Ubuntu 原型 CI 与 Native QA 包，默认/release 仍保持无音频；GNOME、KDE、wlroots 的设备消失、
  强杀恢复和 30 分钟漂移仍待同一 SHA 真机验收。（需求：`PX-REC-LINUX-AUDIO-01`）
- Windows、Linux 与 macOS 15+ 录屏 QA 包新增“系统声音 + 麦克风”模式：两个现有 source 在同一
  音频 worker 和共享时钟内按 48 kHz sample grid 对齐，以 100 ms 水位吸收 packet 抖动，并按
  每路固定 −6 dB 混为现有单条 stereo Opus 音轨。暂停会丢弃两路未提交样本；正常停止会混入
  两路有限尾块，平台包装层也会继续上交重采样尾帧。默认/release、schema v2 与单音源行为不变，
  三平台权限、设备消失、听感及 30 分钟漂移仍待同一 SHA 真机验收。（需求：`PX-REC-AUDIO-MIX-01`）
- 录屏音频 QA 包现在可在开始前选择非默认设备：Windows 枚举活动输出与输入 endpoint，Linux
  枚举 PipeWire sink/source，macOS 15+ 枚举麦克风；macOS 系统声继续遵循系统默认。原生设备
  身份只保留在 caller 绑定、一次消费且全局有界的 Rust 目录中，WebView 只取得短期不透明 token。
  显式设备会固定进本次 source plan，开始前消失时明确失败而不回退；目录枚举失败仍可选择跟随
  系统默认。默认/release 仍不启用录屏，三平台非默认设备、同名设备、拔出与长时漂移待真机验收。
  （需求：`PX-REC-AUDIO-DEVICE-01`）
- 录屏结果库现在支持 VP9 + Opus 双轨首帧缩略图：完整会话读取最终 WebM，中断会话读取首个已
  提交分段；后端先核对 schema v2、轨道编号、OpusHead、48 kHz 声道、CodecDelay 与 SeekPreRoll，
  再只解码首个 VP9 关键帧，不解码音频或遍历完整文件。单轨行为、私有 PNG 缓存和前端懒加载保持
  不变，双轨异常合并入口仍关闭。（需求：`PX-REC-AV-THUMBNAIL-01`）
- 截图尺寸提示和工具栏保留前端事件边界，Pin 与长截图控制窗保留拖动权限。撤回导致 GTK 线程崩溃的原生防拖动改动，恢复原截图逐屏全屏定位和双屏建窗流程。
- Pin 保存确认隔离背景键盘与焦点，窄窗采用纵向动作，短窗正文和错误可滚动；取消和保存重试保留标注。
- 图片侧栏精简为缩略图与 OCR，翻译在 OCR 内切换，移除重复翻译卡和侧栏扫码。点击图片打开独立普通查看器；底部 Pin 式工具栏集中缩放、绘制、OCR、扫码、取色和输出。翻译仍处理识别文字，暂不替换原图排版。
- 新增显式配置的本地增强 OCR：PP-OCRv6 检测 → EdgeGNN 段落 → 原图裁切 → 识别 → CTC。结构化结果记录引擎、段落和置信度，增强配置绕过旧文字缓存；不可用时明确显示 Tesseract 回退。模型不随应用打包，配置步骤见 `apps/legacy-tauri/native/ocr-sidecar/README.md`。
- 设置页现在可以选择并保存增强 OCR manifest，并用实际识别前的同一套校验显示当前引擎、管线/模型身份、缺失资产与 Tesseract 回退；坏模型、错误 SHA 或缺失运行时不会被误报为已安装。
- 增强 OCR 增加可选英语空白档：`setup_models.py --english-spacing` 使用固定官方
  en_PP-OCRv5 mobile rec 逐框复识别。只有英语结果保持全部非空白 Unicode 码点且增加空白时才采用，
  中日混排、货币、编号或符号发生变化时保留 PP-OCRv6 原文；该档位会增加延迟，不默认启用。
  （需求：`PX-OCR-QUALITY-01`）
- 增强 OCR 增加可选文字行方向档：`setup_models.py --line-orientation` 使用固定官方
  PP-LCNet 逐框判断 0°/180°；高窄框先按几何旋成横行，因此同一链覆盖 90°/270°截图。低置信
  结果不翻转，原检测框保持不变；4 张固定四向语料的原始 CER 从 43.75% 降至 0%。
  （需求：`PX-OCR-ORIENTATION-01`）
- OCR 质量基线增加 Firefox 实际栅格化的暗色 UI、代码/斜体、混合语言票据表格与长图，并在采集
  和评测前核对 PNG 路径、普通文件、chunk/CRC、尺寸与 SHA。增强链对规则三列以上表格改为行优先
  复制，票据样本阅读顺序倒置由 36/120 降为 0；普通双栏仍按列阅读。模型权重不随语料入库，暗色
  空白、代码空白和 Linux 峰值内存回退保留在分层报告中。（需求：`PX-OCR-REAL-UI-01`）
- 独立公式识别增加 Firefox MathML 固定语料、PP-FormulaNet-S/plus-S 真推理、LaTeX token/可解析率
  报告和 PP-DocLayout-S 自动路由探针。两种公式模型当前都存在 1/6 不可解析输出，权重约
  232–257 MB、Linux 峰值约 0.9 GiB；自动路由在当前 crop 正样本召回为 0。因此本轮明确保持
  no-go，普通 OCR 继续声明不支持结构化公式，不增加默认或隐藏入口。（需求：`PX-OCR-FORMULA-01`）
- 查看器按不可变图片快照隔离操作，原历史删除不影响已打开图片；绘制沿用现有画布文档，复制、保存和 Pin 使用后端原图合成。原生关闭与输出协调，Pin 创建结果不确定时禁止重复创建。
- 查看器改为无限平移画布，适应窗口可找回图片；移除重复系统标题栏，自绘顶栏提供拖动、最小化、全屏切换和关闭。最小化后再次点击同一图片恢复原窗口及编辑内容。
- 截图选区工具条增加本地 QR Code / Code 39 快捷识别：直接扫描当前会话的原始冻结选区，
  可显示和复制多码结果，不写入历史、不自动打开内容；移动选区会丢弃晚到结果。
  （需求：`PX-CAPTURE-TOOLS-01`）
- 本地扫码增加 Code 128 与 EAN-13，用于物流/资产标签和商品码；QR 与 Code 39 另补小码、低对比、
  旋转、多码、反色、真实坐标还原、坏图和超限场景合同。格式仍使用显式白名单，未验证的 rxing
  格式不会自动暴露。（需求：`PX-CODE-01`）
- 手动长截图支持向上、向下、向左和向右扩展；回到已覆盖区域不会裁掉或覆盖已提交像素，
  控制窗可显式撤销最后一次提交并预览二维画布。选区边界由目标显示器全屏透明 guide 持续标记，
  原生输入透传允许直接滚动底层窗口；每次重捕获前 guide 与控制窗一起隐藏，终止时成组销毁，
  避免边框进入拼接帧或留下孤立窗口。四平台原生透传与混合 DPI 验收仍待完成。
  （需求：`PX-LS-2D-01`）
- 长截图控制窗在 X11、Windows 与已获辅助功能权限的 macOS 上提供可停止的上下左右自动滚动。
  每一步锁定滚动点下的原生窗口与进程、检测用户移动并复用现有重叠质量门；Windows 将混合 DPI
  屏幕的逻辑选区恢复为物理虚拟桌面坐标并在注入前检查 UIPI，macOS 权限缺失时显示准确说明且
  不提供可执行按钮。到底、动态内容、目标变化或输入失败时
  暂停，已拼画布仍可手动处理和输出；用户接管鼠标后不会被恢复逻辑强行拉回。
  （需求：`PX-LS-AUTO-01`、`PX-LS-NATIVE-AUTO-01`）
- 原生 Wayland 长截图在 RemoteDesktop 与 ScreenCast Portal 都可用时提供一次性授权入口。授权只
  请求单显示器与指针，严格核对冻结显示器几何；每一步输入前用最近一次会话裁剪帧复核视觉身份，
  再把后端冻结的选区中心和固定步数发送给 Portal。拒绝、选错显示器、目标变化、取消或窗口销毁
  都会关闭本次 session 并保留旧画布；授权先绑定当前 exact handle，迟到结果不会复活已取消或销毁
  的旧代次，XWayland 不参与输入。GNOME、KDE 与 wlroots 真机矩阵仍待执行。
  （需求：`PX-LS-WAYLAND-AUTO-01`）
- 标注模糊、马赛克和放大镜采样改用预乘 alpha，透明 PNG 边缘不再混入不可见 RGB 形成暗边
  或彩边；对象移动与选中框计入真实笔宽、箭头、测量装饰和 CJK 文字范围，贴边移动不会裁掉
  可见内容。13 种像素工具已在真实 Canvas 覆盖普通、边界及 1×/2× DPR；权威 Rust 组合金图
  超差时会输出 expected、actual、diff 三张审阅图，三轮保存/重开回归同时约束根图、源坐标
  文档和最终 RGBA，防止重复编辑积累缩放、压缩或重采样误差。
  （需求：`PX-ANNOTATION-QUALITY-01`）
- 可编辑图片改为本机内部无损修订链：根图只在 `image_assets` 保存一次，各版本记录累计操作文档
  与扁平结果哈希；复制和落盘 PNG 只含当前渲染像素。同一像素重新进入历史或拖回应用时恢复
  对应版本，查看器与 Pin 始终从根图重放操作，不从上次输出二次采样。历史清理和应用重启不再
  破坏仍被修订引用的根图；旧 iTXt v2/v3 工程继续兼容导入并在保存时迁移。
  （需求：`PX-IMAGE-REVISION-01`）
- Pin 增加用户主动保存的本机工作区：临时贴图保持一次性，书签保存后才会跨重启恢复。工作区记录
  内容修订、位置、缩放、透明度、锁定、置顶、分组和显示器身份；拔掉原显示器或改变 DPI 时会映射
  到当前屏幕并保持窗口可见。图片继续引用唯一根图与累计操作，关闭前保存会更新内部修订，不重复
  编码上一版扁平图；书签和右键入口可直接管理分组，支持创建、重命名、删除、归组和移出工作区，
  窄 Pin 窗口中面板会自适应并滚动。
  （需求：`PX-PIN-01`）
- 托盘新增独立“贴图工作区”浏览器，不改主窗口的“收藏 / 全部”页签。它以轻量摘要和惰性缩略图
  浏览已保存贴图，支持按分组筛选、重新显示、聚焦、归组和内联确认移除；已经打开的条目不会重复
  建窗，移除后保留为临时 Pin。图片只在接近视口时由后端从根图和累计操作重新渲染，缩略图限制为
  两路并发和 64 条有限缓存；WebView 不接触根图、修订文档、窗口标签或存储路径。
  （需求：`PX-PIN-HISTORY-01`）
- 设置页增加 `.clippy.zip` 本地批量交换，可选择完整历史与 Pin 工作区、仅收藏或仅工作区；敏感历史
  默认排除，必须显式勾选。归档保存当前扁平内容以及需要继续编辑时的根图/累计操作，普通 PNG 和
  系统剪贴板仍只暴露当前渲染像素。导入会在写数据库前校验路径、文件数和大小、SHA-256、PNG、
  renderer v2 重放结果及所有关系，再用单个事务合并重复历史、复用同名分组并追加工作区；失败不
  留下半导入数据，新增工作区会在当前显示器上立即恢复。（需求：`PX-IO-01`）

- 历史容量 `0` 正确表示不限；新增、去重置顶、收藏、搜索和容量清理共用持久使用顺序。
  超过 32,766 条的批量清理分块执行并保持事务原子性，恢复有限容量不会持续失败。
- 内部复制的 OCR/译文不会在后续轮询重新入库；数据库、编码和 tmux 暂时失败可重试。
  已打开的 Pin 从持有快照复制，原历史被删除后仍可使用。
- 收起行操作后恢复行焦点；输入框、按钮、文本选区和模态框正确接管键盘。
  搜索、分页和新增/删除事件不会再用旧响应覆盖新列表；翻译与朗读分别管理在途任务。
- Pin 保存关闭期间保护当前编辑版本，系统关窗也要求处理未保存修改；操作重试会清除旧错误。
  马赛克以原图像素采样，默认调色不再偏移通道，截图圆角与导出预览一致。
- 截图输出失败保留编辑或同一产物，按已确认的副作用提供重试；连续忙错误不会解除恢复限制。
  输出期间右键不清空选区，长截图接管失败可回到普通截图，初始化失败页面可退出。
- 设置保存失败明确反馈，重复打开设置保留表单；开发版只清理能证明属于自己的自启动项。
  快捷键录制恢复失败可重试，Save 和关闭不会虚报成功；原生关闭不依赖页面加载。
  更新安装结束有完成、重启或稍后出口；安装失败不显示成功。
- 大文本在识别/解码/格式化前执行预览预算，整数进制转换使用精确整数运算；
  普通图片继续复制入队，工程 PNG 继续专用拖放，图片与 OCR 保持整体滚动。
- X11 有可靠 XFixes 通知时，静态图片首次读取后跳过重复读取与全量扫描；
  其他平台及通知失效时保留轮询。OCR 探测与识别有总截止时间、输出预算及有界队列，
  失败先回收进程再释放许可。
- X11 大 PNG 通过有界 INCR 分块传输，4K/8K 高熵原图不再因请求上限复制失败；
  传输中换图不污染旧请求，接收端停滞/销毁有超时回收，读取前检查属性预算。

本轮验证及平台限制记录保存在本地工作区，不随仓库分发。
下方性能及三平台 CI 叙述属于此前未发布变更的历史验证，不代表本轮分支已运行远程 CI。

### 🐛 修复

- Linux AppImage 不再让 Ubuntu 22 的 GLib/GIO 扫描 Ubuntu 26 宿主的 dconf/GVFS 模块；封装时
  在 GTK hook 首次调用桌面工具前把 GIO 模块目录隔离到 AppDir，同时保留随包分发的 GTK/WebKit
  与 GLib/GIO。Ubuntu 26 原生 Wayland 启动不再出现缺失符号，双屏协议连接与混合缩放保持正常。
  （需求：`PX-REC-WAYLAND-QA-01`）

- Windows 的 VP9 录屏原型不再把含 MinGW/pthread 符号的上游预编译库交给 MSVC 链接器；原生 CI
  改从固定 SHA-256 的 libvpx 1.16.0 源码生成 v143 工程并用 MSBuild 构建，关闭不兼容符号重写的
  LTCG、保留 `MaxSpeed` 优化并安装公开头文件；GNU 预编译包只允许 GNU 目标使用。
  （需求：`PX-REC-01`）
- 增强 OCR 对同一表格行内存在轻微纵坐标抖动的多个文字框，改为在半个中位行高内先按横坐标排序；
  金额、编号和单元格文字不再因 1–2px 的检测偏差交换顺序。新增 row/cell 双层质量合同，分别验证
  检测粒度、原始 reading order 和几何可恢复性。（需求：`PX-OCR-TABLE-01`）
- 增强 OCR 在 EdgeGNN 把普通相邻行拆成多个 singleton 时，会按同栏、正常行距和近似字号保守合并
  视觉段落，避免复制结果在每一行之间插入多余空白行；大段距、标题和跨栏边界保持分开。
  （需求：`PX-OCR-QUALITY-01`）
- 恢复剪贴板主窗口的轻量设计，移除手动“打开图片”按钮及全局 `Ctrl/Cmd+O` 拦截；图片仍由
  系统剪贴板监听自动进入历史。图片预览与 OCR 结果改由同一个外层区域连续滚动，长 OCR 不再
  被限制在 200px 的嵌套滚动框中。
- 图片、URL、HTML、Markdown 与代码预览加入渲染代次隔离；快速切换条目时，旧图片加载、尺寸、
  错误、OCR 和延迟库结果不能再覆盖当前预览。可编辑 PNG 改为拖入主窗口继续编辑，普通 PNG
  不会绕过剪贴板队列，常态界面仍不增加打开按钮或快捷键。
- 剪贴板图片在编码前校验单边尺寸、总像素和精确 RGBA 长度；合法 4K/8K 保持原分辨率，异常
  提供者不会触发超大 PNG 编码或每 500 ms 重复刷写警告。
- 主窗口通过快捷键、托盘、选择条目或关闭按钮显式隐藏时，原生层会先通知 WebView 释放列表、
  预览和翻译快照；修复窗口已经失焦、没有新 `blur` 事件时最多 10,000 条历史仍长期驻留内存。

### ⚡ 性能

- Pin 显示图改走按窗口 label/revision 隔离的 `pin-frame` 原生协议，响应直接接管 PNG 字节，
  不再经过 Rust base64、JSON、JS 解码和 Blob URL；复制、保存和画布仍从后端权威原图读取。
- 剪贴板长历史改为按文本/图片真实行高计算的窗口化列表；10,000 条历史只挂载视口附近不足
  20 行，并保留完整滚动高度、无限分页、键盘跳转和无障碍总数/序号。屏外缩略图同步释放。
- 拖动主窗口时只保留一个位置保存 debounce worker，不再为每个 `Moved` 事件创建睡眠线程，
  消除持续拖动时的线程与栈内存峰值，同时仍在停止移动 300 ms 后保存最终坐标。
- 截图覆盖层未编辑时直接显示资源协议已解码的原图，首次标注或调色时才分配合成 Canvas；
  双屏 4K/1600p 会话避免约 49 MiB 重复 Canvas 像素，并省去首帧整图复制。
- 链接预览缓存会清理 7 天前的过期记录，并只保留最近 512 条，避免数据库随历史链接无限增长。
- 图片历史的原图读取、base64 编码与 128 px 缩略图解码/缩放改到 blocking pool；冷缓存同时
  出现多张截图时不再占满 Tauri async worker，并以两路并发限制全尺寸解码的 CPU/RSS 峰值，
  缓存命中路径保持直接返回。
- 打开可编辑版本后，Pin 运行时只保留唯一一份根图字节和不含 base64 的轻量工程元数据；
  默认保存不再重建自包含 iTXt，也不会让每个版本重复携带原图。
- Tesseract 可执行路径探测在进程内缓存，安装或路径失效时主动刷新；同一图片的预览/翻译 OCR
  合并为一个在途任务，所有 OCR 消费者全局单并发，避免快速切图时重复启动重型子进程。

### 🔧 验证

- 智能擦除建立文字、规则网格、自然纹理、强边缘和大图五类固定语料，对 OpenCV Telea、
  Navier–Stokes 与 Apache-2.0 量化 LaMa 做匿名质量和 CPU/RSS 基准。LaMa 虽在 4/5 样本排名
  第一，但强边缘存在不可接受色晕，且当前 CPU 延迟、内存和研究运行栈超过交付门槛，因此未增加
  产品入口或模型依赖；证据由纯标准库 verifier 锁定。（需求：`PX-SMART-01`）
- 新增图片修订迁移、去重、精确回链、历史清理、数据库重开、根图重放和事务回滚测试；旧 iTXt
  导入合同继续由兼容测试覆盖。
- 新增预览异步切换、工程 PNG 拖放、OCR single-flight/全局并发和 4K/8K 图片预算回归测试。
- 当前 HEAD 的 Windows、macOS、Ubuntu 22.04 原生 CI 全部通过；GNOME Wayland 连续五次有效
  Pin 关闭后，service cgroup PSS 在首次建立 WebKit/图像分配高水位后稳定，没有随关闭次数线性增长。
- GNOME Wayland/WebKitGTK 隔离实测 10,000 条混合历史（2,000 张图片）：全过程只挂载 10–15 行，
  完整向下、向上、再次向下遍历均无滚动失败、崩溃或 OOM；第二次遍历后 PSS 相对首次遍历末端
  只增加约 9 MiB。显式隐藏后列表对象从 10,000 条归零，15 秒后 cgroup PSS 回落约 8 MiB。

## v0.1.20

### 🐛 修复

- **修复截图覆盖层长时间无响应或黑屏**：冻结帧改走受限的本地 `capture-frame` 资源协议，
  以无损 32-bit BMP 交给 WebView 原生解码，避免双屏约 50 MiB 原始 RGBA 阻塞 Tauri JS IPC；
  协议不可用或尺寸校验失败时仍自动回退到原始 RGBA 路径。
- **保持混合缩放屏幕的原生分辨率**：覆盖层画布严格使用每块显示器的物理像素尺寸，不再被
  WebKit 整数 DPR 二次放大，也不再把显式 3x 缩放裁到 2x；标注、复制、保存和 Pin 的权威原图
  与 Rust 合成链路不变，没有降采样或有损编码。
- **限制 Wayland 覆盖层使用的平台提示**：`always-on-top`、`keep-above`、`stick` 和窗口类型提示
  只在 X11 使用，避免向 Wayland 合成器叠加不受支持的 X11 窗口状态。

### ⚡ 性能

- GNOME Wayland 混合缩放双屏（3840×2160 + 2560×1600）端到端首帧从 v0.1.19 的
  2019/2069 ms 降至连续三轮 557/799、596/867、583/860 ms；三轮均使用 Mutter/PipeWire
  原生帧，没有协议回退、PipeWire 缺帧、超时或 WebKit 崩溃。
- 原始 RGBA 兼容路径把首帧直接写入最终画布，只在首次标注或调色时按需创建不可变底图，
  避免未编辑截图的额外全屏画布和整帧合成。

### 🔧 发布与验证

- 新增无损 BMP 头、BGRA 通道和错误尺寸单测，以及资源协议优先、RGBA 自动回退、3x 原生画布
  回归测试；完整 Rust、前端、Clippy、格式和 Tauri 生产构建检查通过。

## v0.1.19

### 🐛 修复

- **恢复 GNOME Wayland 混合缩放双屏的即时截图响应**：Mutter `RecordMonitor` 在 GNOME 50.1
  上可能让外接屏进入 PipeWire streaming 却始终不送首帧，进而触发 350 ms 等待和慢速 PNG
  兜底。现在按每块屏的 stage 逻辑矩形调用 `RecordArea`，仍直接取得各屏原生像素；同机连续
  5 轮双屏实测均为 108–130 ms，HDMI-1 不再缺帧。
- **恢复正式 Linux 包的 PipeWire 低延迟截图路径**：默认、`--no-default-features`、CI 与 release
  构建都会链接 Mutter/PipeWire 后端；仓库内补丁使 `libspa` 可在 Ubuntu 22.04 的系统 PipeWire
  头文件上编译，避免发布包退回秒级 PNG 截图。
- **保持 4K 大尺寸 Pin 的屏显清晰度**：移除超过 700 万像素便静默跳过补偿的旧阈值，支持
  3840×2160 屏在 150% 桌面缩放下生成 5120×2880 WebKit 缓冲图。新 Q7 定点反投影在同一
  高频测试上的 PSNR 不低于旧 f32 实现；复制、扁平保存和可编辑工程仍保留原始/权威像素。
- **阻止关闭后的 Pin 后台任务污染同名新窗口**：取消、完成和事件发布统一在线性化状态内判定，
  已关闭的排队任务会在 PNG 解码前退出，旧任务不能把清晰版发送给后来复用 label 的窗口。

### ⚡ 性能

- **截图编辑只合成选区及必要效果邻域**：不再为了 4K 冻结帧中的小选区调整、模糊、编码并重新
  解码整张图。3840×2160 输入中的 640×480 选区只处理 688×528 工作集，release 实测约
  89 ms；跨边界模糊、马赛克、放大镜、聚光和矢量标注保持原有输出语义。
- **降低高分屏 Pin 补偿内存并避免阻塞首帧**：使用按需 Lanczos 行缓存、Q7 缓冲与逐行反投影，
  多张 Pin 全局串行计算并在后台更新显示；单个 RGBA 平面设 64 MiB 明确预算，超限时记录原因并
  回退原图，不再在几何阶段静默降质。

### 🔧 发布与验证

- 三平台 CI 增加 Linux release 二进制 PipeWire 链接检查，防止后续构建再次裁掉低延迟主路径。
- macOS Intel 与 Apple Silicon 继续使用 Tauri Ad-Hoc 签名；Windows 未配置正式 PFX 时继续使用
  临时自签名 Authenticode，并在发布说明中保留 SmartScreen 信任边界提示。

## v0.1.18

### ✨ 新功能

**建立 Linux、Windows 与 macOS 平台能力层**
- 后端按目标系统编译截图、自动粘贴、窗口层级、快捷键、OCR 安装和 tmux 实现，通过 typed IPC
  暴露结构化能力与 reason code，不再通过浏览器信息猜测平台。截图诊断会一并记录操作系统、会话、
  XWayland、各 Portal 接口版本以及可用/需授权/降级/不支持状态，但不记录剪贴板、token 或密钥。
- 设置页“关于”按同一份能力结构展示每项功能的可用、需授权、受限或不支持状态及本地化原因，
  同时列出桌面会话、XWayland 和具体 Portal 接口版本。
- Windows 使用原生前台窗口恢复与 `SendInput`，macOS 使用应用激活与 `CGEvent`；系统安全模型拒绝时
  保留复制结果并明确降级为 copy-only。macOS 另行处理屏幕录制、辅助功能、Spaces 与全屏辅助窗口。
- Windows 配置、Portal restore token 等私有文件使用受保护 DACL，只允许当前用户访问；滚动更新
  通过 `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)` 原子覆盖，避免第二次保存因目标已存在而失败。
- 非 GNOME Wayland 使用 XDG GlobalShortcuts Portal：按 XDG/xkb 语法提交建议组合，逐项核对 Portal
  实际接受的绑定；录制或修改快捷键会取消待确认请求并关闭旧 session。GNOME Wayland 继续使用
  Ubuntu 22 可用的 GSettings/D-Bus，Portal 不可用或被拒绝时保留可操作的手动绑定提示。
- 公共 Tauri 配置只保留跨平台字段，Linux、Windows、macOS 分别生成 deb/AppImage、NSIS/MSI、
  app/DMG。普通 CI 专注三平台源码门禁；手动 Native QA workflow 按同一平台配置生成四架构测试包，
  Windows 使用临时自签名并核对 Authenticode，macOS 使用真实 ad-hoc 签名，并在 Ubuntu 24 运行
  Ubuntu 22 构建的 AppImage 可视 smoke。
- Windows 正式 release 强制导入带代码签名私钥的 PFX，以 SHA-256 和 RFC 3161 时间戳签名；上传前
  同时验证 NSIS/MSI 的 Authenticode 状态和证书指纹；未配置 PFX 时改用 runner 临时自签名证书并在
  发布说明明确提示 SmartScreen 风险，不把自签名误写成公共 CA 信任。
- release tag 必须是合法 SemVer、可从 `main`/`dev` 到达，并与 Tauri、Cargo 和 CHANGELOG 精确一致；
  正式构建前还会核对同一 SHA 的三平台 CI 与 updater 密钥。Linux x64、Windows x64、macOS
  Intel/Apple Silicon 四个 updater 目标全部构建成功后才发布；macOS 使用 Ad-Hoc 签名并在发布说明明确
  标注未经过 Developer ID 公证，Windows 未配置 PFX 时使用临时自签名证书并提示 SmartScreen 风险。
- OCR 探测与执行共用同一个已验证路径，依次支持 `CLIPPY_TESSERACT_PATH`、随包 sidecar、PATH 和
  三平台常见安装目录；设置页在未捆绑 sidecar 时显示 Linux、Windows、macOS 对应安装方式。
- Ubuntu 22.04 重新成为 Linux 最低构建基线：默认依赖图使用 Jammy 可编译的截图实现，
  `pipewire-rs` 仅作为较新 Linux 可显式启用的增强 feature。

**贴图画布支持单文件可编辑 PNG 工程**
- 画布、交互和导出统一使用原图像素坐标；分数缩放下的清晰度补偿图只负责普通贴图显示，
  不再导致标注在保存时按补偿图/原图尺寸比例漂移。
- “保存可编辑 PNG”把最新合成图放进标准 IDAT，同时用真正压缩的 `clippy-project` iTXt
  保存 v3 工程（原图、尺寸/哈希、标注、调整、渲染器版本与合成像素摘要），保存后同一合成像素可
  立即粘贴；
  主窗口可用“打开图片”或 Ctrl+O 恢复并继续编辑。
- 可编辑文件明确提示包含未打码原图；“导出扁平 PNG”会去掉工程元数据，供模糊/马赛克后安全分享。
  编辑后的 Copy/Ctrl+C 始终复制最新合成像素，不携带工程块。
- 工程文件在 Rust 与 TypeScript 两层校验格式、PNG、尺寸、哈希、有限数值、对象 ID 和资源预算；
  普通 PNG、损坏工程、v1 和未来版本保留 IDAT 并按扁平图片打开。保存采用同目录临时文件原子提交，
  应用不会生成自己无法重开的工程。

**GNOME Wayland 上的窗口速选（自带 Shell 扩展）**
- 起因：GNOME Wayland 下客户端拿不到任何窗口的屏幕坐标，速选只能看到 XWayland 客户端
  （本机实测一整个会话只有 0~1 个）。逐个实测排除了 `Shell.Introspect.GetWindows`（只有宽高、
  且限定 xdg-desktop-portal 调用）、`Shell.Screenshot`（白名单外一律拒绝）、`Shell.Eval`（已禁用）、
  `ext-foreign-toplevel-list-v1` / `wlr-foreign-toplevel-management`（协议不含几何，Mutter 也不实现）、
  AT-SPI `Component.GetExtents`（原生 Wayland 窗口位置恒为 (0,0)）。唯一持有这份数据的是
  gnome-shell 自己，所以 Clippy 附带一个只上报窗口矩形的小扩展
  （`gnome-extension/clippy-windows@clippy.local/`，`include_str!` 内嵌，deb/AppImage/dev 同一份）。
- **设置 → 截图** 新增服务卡片：安装 / 卸载 / 重新检测，状态用低透明度的绿（在跑）、
  橙（装好了待注销、或被系统关掉了全部扩展）、红（未安装）底色 + 同色左边框区分。
- 安装**只能由用户点击触发**，应用绝不擅自往用户的 GNOME 里塞扩展；启动时只做自检
  （内容过期就静默升级、目录被手工删掉就清掉 gsettings 孤儿条目）。
- 装完需要**注销一次**才生效（Shell 不热扫描新扩展目录），安装后明确提示；**卸载即时生效**，
  不需要注销。deb `purge` 时兜底清理各用户目录下的扩展。
- 令牌：`GetWindows` 要求出示扩展目录里的 0600 令牌文件内容（32 字节随机数）。窗口标题会泄露
  用户在做什么，所以不对本机所有进程开放；挡得住其他用户与沙箱应用（有 session bus 但读不到
  `$HOME`），挡不住同用户的普通进程——同用户之间本来就没有边界，这点在文档里写明，不假装解决。
- 首次在 GNOME Wayland 上遇到速选不可用时，覆盖层给一条能照着做的提示（去设置页安装 + 注销），
  只提示一次（`capture_probe_hint_shown`）：没有这个服务照样能自由框选，反复提示纯属打扰。
- 扩展同时负责**拍冻结帧**（协议 v2 的 `Screenshot(s token) -> s`，同一个令牌把关——
  一整屏画面至少和窗口标题一样敏感）：拍整个 stage，不含光标、不闪白、不往图片目录写文件，
  落在 `$XDG_RUNTIME_DIR/clippy-shots/` 下的 0600 临时文件，Clippy 读完即删
  （Rust 侧只接受这个目录里的 `.png` 路径）。于是 GNOME Wayland 上的后端顺序变成
  扩展 → wlroots → Portal（非交互）→ GNOME → xcap。服务卡片因此改名 "GNOME Screen Helper"，
  文案覆盖两项能力。
- 新增 **"Update pending"** 状态：`ReloadExtension` 实测已废弃（`NotSupported:
  ReloadExtension is deprecated and does not work`），所以 Clippy 升级后磁盘上是新版、
  跑着的还是上次登录加载的旧版。这时卡片不再谎称"已就绪"，而是提示注销一次；
  期间窗口速选照旧可用，扩展截图自动回退到别的后端。

**设置页分页**
- 拆成 常规 / 截图 / 翻译 / 关于 四页，配 roving tabindex 与方向键/Home/End 导航，
  记住上次停留的分页。面板只切 `hidden` 不销毁——各控制器在装配时就抓住了元素引用。

**贴图窗口置顶，并且落回原来的位置和大小**
- 扩展协议抬到 **v3**，新增 `PlaceWindow(s token, u pid, s marker, i x, i y, b reposition, b above) -> b`。
  GNOME Wayland 上客户端既不能给自己定位、也不能自己抬到最上层——`set_position` 与
  `set_always_on_top` 都是**静默空操作**，所以"贴图出现在屏幕中间、随手被别的窗口盖住"
  一直是这条限制的表现，不是代码漏了。唯一能做到的地方还是 gnome-shell 进程内部
  （`MetaWindow.move_frame` / `make_above`）。摆位与置顶都是**能则用**：两条路都失败只意味着
  位置或层级不理想，绝不让贴图本身失败。X11 上照旧走 Tauri 自己那套。
- 截图选区的桌面逻辑坐标随 `commit_capture_action` 的新 `origin` 参数传到后端，贴图就落在
  刚才框的那块上，大小也一致（只缩不放地钳进工作区）。窗口位置是 `origin − 12 逻辑像素`：
  要盖住原处的是内容区，而内容区相对窗口原点偏移一圈阴影留白。
- **从剪贴板历史里再 Pin 同一张图也回原处**：`PinOriginRegistry`（`pin/origins.rs`，
  挂在 `AppState.pin_origins`，最多记 16 条）在"复制成功之后"登记来源矩形。键是
  **解码后像素**的 sha256（宽高一起进哈希），不是 PNG 字节——图片经 arboard 走一圈是原始 RGBA，
  watcher 会重新编码，PNG 字节不稳定，按字节比对必然认不出来。
  从别处复制来的图没有位置信息，仍旧居中显示，这是设计。
- ⚠️ 协议抬版之后**已登录的会话必然是 `stale`**（设置页显示 "Update pending"），
  此时摆位与置顶会退回 Tauri 那套、在 Wayland 上看起来像没生效。注销重登一次才生效。

### 🔄 变更

**截图改成"一个窗口走完全程"（参考 [flashot](https://github.com/poneding/flashot)，MIT）**
- 独立的截图编辑器窗口删除：选区、标注、图像调整、提交现在都发生在冻结画面覆盖层里。
  设置里的 "After Selecting"（`capture_commit_action`）随之删除——没有"转到编辑器"这个分支了。
- 默认就是选区模式：**点一下空地即整屏**，鼠标悬停在窗口上点一下取那个窗口，拖拽取自由区域。
- 点击或拖拽**不再直接结束**：完整工具条贴在选区旁边（16 个标注工具 + 颜色/线宽 + 撤销/重做 +
  图像调整 + 翻译/保存/贴图/对钩/取消），选区仍可拖动与八方向缩放。铺满全屏时内部拖拽回到重新框选。
- 点对钩直接把**裁剪 + 标注后的 PNG 复制进剪贴板**（`commit_capture_action`）：
  裁剪在前端画布上完成，后端不再按选区裁第二遍——那会丢掉画布上的标注。
  选区翻译仍走后端裁剪，OCR 要的是原始像素。

**贴图窗口调不透明度的按键从 Ctrl+滚轮改成 Shift+滚轮**
- WebKitGTK 把触控板捏合合成成 ctrl+滚轮，留着这个绑定的话捏合会顺手把贴图调成半透明。
  现在 ctrl/meta+滚轮在贴图上是**彻底的空操作**（照旧 `preventDefault`，不落给页面缩放）。

### 🐛 修复

- **截图复制完去 Pin 剪贴板条目，贴出来的是上一张图**。根因是**前端焦点索引漂移**，
  与入库快慢无关（用户的库里那几张新图 id、哈希、字节数全都对，是焦点指错了行）：
  - 面板一失焦就 `releaseMemory()` 把列表清空，而 `releaseNavigation` 当时把 `focusedRow`
    归成 **0**——列表已经空了，0 是个不存在的行。接着 `clip-added` 到达，`prependClip` 把这个
    幻影焦点当真、按 `focusedRow + 1` "让"给新条目，于是重新打开面板时焦点停在**第二行**。
    Pin 的两个入口（全局快捷键与 Ctrl+P）都读 `getFocusedClip()`，列表行上又没有 Pin 按钮，
    所以从历史里 Pin 出来的必然是上一条。躲在后台连截两张，焦点就掉到第三行。
  - 两处一起改：`releaseNavigation` 现在报 `focusedRow: -1`（"没有焦点行"，重新加载时
    `normalizeAfterRefresh` 会收拢成 0，所以打开面板照样高亮最新那条）；`prependClip` 改成
    **按 id 跟踪焦点**而不是做索引加减——用户正看着的那一行不该在眼皮底下换成别的内容。
    顺带修掉第二个老毛病：同一张图再复制一次时 `insert_clip` 按哈希去重、只把它顶到最前，
    列表长度不变，原来的 +1 纯属把焦点推歪。
  - `js/clipboard-list.js` 与 `react/main/clipboardStore.ts` 两份实现同时改（前者目前运行时
    不生效，但只改一份的话渲染一旦切回去 bug 就复活），regression guard 钉住两边都不做索引加减。
  - 覆盖层工具条上的图钉那条路本来就是对的（用的是刚提交的那份 PNG 字节，标签也唯一），
    与这个 bug 无关。
- **顺带缩掉自己复制的内容进历史的延迟**（排查上面那条时先怀疑的是这里，实测不是根因，
  但改进本身是对的）：点对钩的 `Copy` 只把 PNG 写进系统剪贴板（`capture/mod.rs`），
  **入库是 watcher 下一次轮询才做的事**，而那是个 500 ms 的裸 `thread::sleep` 循环，
  没有任何唤醒口。现在 `writer.rs` 的三个写入口写成功后都敲一下 `wake::nudge()`，
  watcher 的等待换成带待处理标记的条件变量（`clipboard_watcher/wake.rs`），当场醒来把它收进去，
  窗口期从最多 500 ms 缩到几毫秒。
  **没有改成"写入方自己 `insert_clip`"**：watcher 的哈希算的是它自己从剪贴板 RGBA 重新编出来的
  那张 PNG，与我们手里的字节几乎不可能一致，写入方插一条之后 watcher 500 ms 后还会因为哈希不同
  再插一条；要让两边一致就得用 watcher 的编码器把整图再编一遍，那正是刚从提交热路径上省掉的
  开销。入库仍然只有 watcher 一条路径——哈希基准、去重、`clip-added` 全都不变。
  用布尔标记而不是裸 `notify_one()`，是因为敲的时候 watcher 可能正忙着编码上一张图，
  裸通知会被丢掉。
- **全局 Pin 快捷键不再退回前端列表缓存**：原来是 `getFocusedClip() || getLatestClip()`，
  而 `getLatestClip()` 读的是内存缓存 `_allClips[0]`，读库兜底只在列表整个空掉时才生效。
  现在没有明确焦点行时**一律问后端要最新一条**（`js/pin-target.js`）。
- **删掉没有调用方的 `pin_screenshot_image`**：独立的截图编辑器窗口下线后它就没人调了，
  留着等于白留一个"从任意 base64 开窗"的入口。
- **装上扩展之后按截图快捷键直接 panic**（`Cannot start a runtime from within a runtime`）：
  ashpd 打开了 zbus 的 `tokio` feature，于是 `zbus::blocking` 内部用一个静态多线程 runtime 做
  `block_on`，而 tokio 不允许在已进入 runtime 的线程上再起一个。实测 async worker 线程上必炸、
  `spawn_blocking` 线程侥幸能过——于是"装扩展前一切正常、装完就崩"：没装时 `probe()` /
  `hint_needed()` 在碰 D-Bus 之前就返回了。新增 `dbus.rs` 作为阻塞 D-Bus 的唯一入口
  （先跳一条干净的 OS 线程再开连接），扩展与 `org.gnome.Shell.Screenshot` 两处共六个调用点
  全部改走它；`dbus::tests::blocking_calls_survive_inside_an_async_task` 正反两个方向都钉住。
- **按截图快捷键弹出来的是系统的截图界面**：xdg-desktop-portal 的非交互截图在第一次使用前要弹
  一次系统授权对话框，而 gnome-shell 只允许**当前聚焦的应用**弹它（实测
  `AccessDenied: Only the focused app is allowed to show a system access dialog`）。截图由全局
  快捷键触发，此刻 Clippy 没有聚焦窗口，于是这条路必然失败、并回退到 `interactive = true`——
  在 GNOME 上那就是 GNOME 自己的截图 UI。现在 GNOME Wayland 优先走自带扩展拍帧，
  交互式回退整条删掉：宁可干净地失败，也不能让用户按 Clippy 的快捷键看到系统截图界面。
  （顺带记一笔：Portal 的权限按 app id 存，而 app id 来自 systemd scope，dev 下是 `code`，
  所以"我记得授权过"跟当前进程能不能用是两件事。）
- **截图往用户的图片目录里堆文件**：xdg-desktop-portal-gnome 把每张非交互截图写成
  `~/图片/Screenshot-N.png` 并把处置权交给调用方，而 Clippy 只读不删，攒出过几十个残留文件。
  现在 Portal 与扩展两条路的返回文件都由 `TemporaryScreenshotFile` 兜住，
  解码成功与否都会在作用域结束时删除。
- **"截屏是黑的"**：冻结帧本来就是正常的，黑的是覆盖层窗口自己——Wayland 不允许客户端摆放窗口，
  Tauri 的 `position()`/`set_size()` 被 GNOME 静默忽略。改为配置底层 GTK 窗口，
  由合成器 `fullscreen_on_monitor` 铺满按最大重叠面积选出的显示器。
- **截图完成后整屏白 2 秒才出画面**：覆盖层建窗就 `show()`，于是加载 webview、取 payload、
  解 PNG 的整段时间里用户盯着的是 webview 默认底色（白）铺满整屏。改为隐藏建窗 +
  前端画完首帧再调 `mark_capture_overlay_ready` 显示，窗口与 webview 底色同时设为不透明黑；
  前端出错时也立刻显示（否则错误提示没机会露面），并有 2.5 秒超时兜底，避免加载失败留下
  一个看不见又按不了 Esc 的会话。焦点给光标所在那块覆盖层，不再是"谁先画完谁拿"。
- **dev 构建下截图首帧要等一两秒**：`[profile.dev.package]` 给 `image`/`png`/`fdeflate`/
  `miniz_oxide` 等开 `opt-level = 3`。2560×1600 冻结帧的 PNG 编码从 1408 ms 降到 414 ms
  （本机实测），自己的代码仍不优化，调试体验不变。
- **截图里的画面缩放不对**：xcap 的 `Monitor::width()` 在 1920×1200/scale 1.3333 的桌面上返回 2880×1800，
  既不是逻辑尺寸也不是物理尺寸；改按 `round(帧像素 / scale_factor)` 归一化。
- **窗口速选框歪了**：`xcap::Window` 给的是 X screen 原始像素的**客户端**矩形，
  混了坐标空间（实测一个 QQ 窗口被报成 2598 像素宽）；现在先按 `X 像素 / 逻辑像素` 折算，
  再减掉 `_GTK_FRAME_EXTENTS`（CSD 阴影），小于 20 逻辑像素的候选丢弃。
- **窗口速选按"面积小的赢"来判遮挡，答案与肉眼相反**：一个大窗口压在小窗口上时选到的是
  看不见的那个。改为真正的堆叠顺序——扩展侧 `sort_windows_by_stacking().reverse()`，
  X11 侧读 `_NET_CLIENT_LIST_STACKING`（协议自下而上，同样反转），枚举不到的窗口沉到最底；
  前端 `windowAt` 取第一个命中的候选，被完全遮住的窗口自然选不到。
- **可见的窗口被当成最小化而整个消失**：xcap 的 `is_minimized()` 把一个正常显示的 QQ 窗口
  报成已最小化，于是唯一的候选被丢掉。改为读 ICCCM `WM_STATE`（首值 `3 == IconicState`），
  用的是模块本来就持有的那条 X 连接。
- 顺手删掉随编辑器窗口一起失去入口的三个命令（`copy_screenshot_image`、`save_screenshot_image`、
  `save_screenshot_image_as`）：它们接受任意 base64 就写文件/剪贴板，留着是没人用的攻击面。
- **在贴图上用触控板捏合会把整个页面缩放掉**（内容溢出窗口、工具栏错位）：React 17+ 把
  `wheel` 注册成**被动**监听器，所以写在 `onWheel` 里的 `preventDefault()` 是空操作，
  而 WebKit 把捏合合成成 ctrl+滚轮、默认行为就是页面缩放。改为自己用 `{ passive: false }`
  注册原生监听器并无条件 `preventDefault`；同时吃掉 WebKit 专有的 `gesturestart/change/end`
  与 Ctrl+`+`/`-`/`=`/`_`/`0` 这几个页面缩放快捷键（`+`/`-` 顺手转成贴图自己的缩放）。
  后端再加一道锁：`pin_window.rs` 在建窗时把 WebKitGTK 的 `zoom_level` 钉在 1.0，
  `zoom-level` 通知里发现被改动就改回去（比较留容差，严格比较会让回调自己触发自己）。
  滚轮缩放贴图不受影响——那是我们自己处理的手势，不是页面缩放。
- **拖动贴图有时被识别成"选中图片"，整块刷成橙色**（Ubuntu 的系统强调色）：
  拦掉 `selectstart` 与 `dragstart`（文本贴图的 `<pre>`、输入框与 `contenteditable` 例外，
  否则文本贴图就没法划选了），图片加 `-webkit-user-drag: none`，并把 `::selection` 底色兜底成透明。
  **窗口照旧可以拖动、也照旧可以点击获得焦点**——只是不再选中内容。
- **截完图按全局 Pin 键，贴出来的还是上一张**（前两轮都没修到根上）。真正的触发条件是
  **右侧预览或左侧编解码侧栏开着**：这时失焦不隐藏主窗口（`window_events.rs::
  should_hide_on_focus_loss`），前端也就不会 `releaseMemory()`（`app.js::onWindowBlur`），
  于是整份列表连焦点一起活过整个截图流程。而 `prependClip` 是**按条目**跟踪焦点的
  （用户正看着的那行不该在眼皮底下换成别的内容，这是对的），新截图插到第 0 行后焦点跟着
  老条目挪到第 1 行——按 Pin 贴的就是上一张，再截一张就掉到第 2 行。
  两道独立的修法：
  - `resolvePinTarget` 新增第三个参数 `panelFocused`，只有 `document.hasFocus()` 为真时
    才信焦点行；全局快捷键不会抢焦点，所以面板没焦点就一定不是"用户正看着的行"，
    一律问后端要最新一条。漏传参数时退化成"问后端"，慢一点但绝不会贴错。
  - `onWindowFocus` 两条分支都 `restoreRender()`。以前只有"不脏"那条复位，
    而 `refresh()` 里的 `normalizeAfterRefresh` 只做钳位、不复位，于是面板不可见期间
    来了新条目时，打开面板高亮的是第二行，按回车/Ctrl+P 命中的也是上一条。
### ⚡ 性能

**截图从按下快捷键到覆盖层出现：1449 ms → 901~957 ms**（本机实测，dev 构建，
单屏 2560×1600 物理 / 1920×1200 逻辑，GNOME 50.1 Wayland）

- 先量后改。新增 `StageTimings`：每次会话在 `CaptureManager::reveal` 打一条分段汇总日志
  （冻结帧 / 窗口候选 / 建窗与 webview / 后端交付 / 前端绘制），更细的分解用
  `cargo test --lib capture_stage_timings -- --ignored --nocapture`。
  结论之一是**报障猜的"获取窗口导致变慢"并不成立**：窗口枚举全程 3~4 ms，
  1449 ms 里占千分之三。
- **冻结帧像素不再走 JSON。** payload 去掉 `pngBase64`，改由新命令 `get_capture_frame`
  以二进制 IPC 直传原始 RGBA，前端 `new ImageData` + `putImageData` 铺进离屏 canvas。
  省掉的是同一张图被处理四次：Rust 编 PNG（215 ms）→ base64（3 MB 字符串）→
  webview `atob` → WebKit 解 PNG。后端交付 225 ms → ~0 ms，前端解码绘制 453 ms → 108~156 ms。
  字节数反而更大（16 MB vs 2.2 MB），但两头都是零编码。
- 隐藏自己的窗口之后那 140 ms 合成器落定等待改成**按需**：快捷键截图的常态是面板本来就没开着
  （`hide_sources` 返回空），这时白等纯粹是加在感知延迟上的。面板开着时照旧等，
  少了它会把 Clippy 自己的面板烧进冻结帧。
- 剩下的 550 ms 冻结帧**是地板**：gnome-shell 在自己进程里把 stage 编码成 PNG 才交回路径，
  而 Shell 的 typelib 里 JS 能碰到的像素导出路径全都要么落 PNG、要么给一个不透明的
  `Clutter.Content`，扩展这一侧没有拿到原始像素的路。已在文档里写明，别再重复调研。
- `env_logger` 默认过滤器设为 `clippy_lib=info,warn`。此前默认只放行 `error`，
  于是所有 `log::info!`/`log::warn!`（包括"覆盖层超时未报告首帧"）都是写给空气的，
  排障线索一条都看不到；`RUST_LOG` 仍然优先。

**贴图缩放的每帧开销**（滚轮缩放走 `update_pin` → `resize_pin_window` → `keep_pin_above`
→ `PlaceWindow`，而 `update_pin` 是同步命令、**跑在主线程上**，这条路上的任何阻塞都直接卡 UI）

- **session D-Bus 连接改成复用**（`dbus.rs`）。`Connection::session()` 每次都要重做一轮
  SASL 握手 + `Hello`（1~2 ms），而缩放时每帧要发两次（`GetVersion` + `PlaceWindow`）。
  连接缓存在 `OnceLock<Mutex<Option<Connection>>>` 里（`zbus::Connection` 是 Arc 支撑的
  Send+Sync 句柄，克隆很便宜）。失效判据是 `worth_reconnecting`：`Error::MethodError`
  说明对端**应答了**，连接是好的，绝不能重连重试；其余错误才丢缓存重连一次。
  **存入缓存的判据（`worth_caching`）必须是它的反面**：只按 `result.is_ok()` 判会把一条被
  业务错误拒绝、但本身完好的连接扔掉，于是"扩展没装 / 版本不对"这类每次都失败的探测，
  每一次都要重新握手一遍，而这条路上有跑在主线程的调用方。
- **`place_window` 的前置检查加缓存**（`capture/shell_extension.rs`）。以前每帧都要
  读 `metadata.json`、比一遍 gsettings `enabled-extensions` 那串 13 KB 字符串、发一次
  `GetVersion` 协商协议、再读一次令牌文件。现在结果缓存在 `placement_token()`：
  成功一直有效，失败 30 秒后重试（用户可能刚在设置页装上），`install()`/`uninstall()`
  以及 `PlaceWindow` 自己报错都会立刻作废缓存。
- **`update_pin` 的应答不再带图片。** 新增 `PinState`（label、内容尺寸、scale、opacity、
  locked、position），**故意不含 `imageBase64`/`text`**：每帧把整张图重编一遍 base64
  纯属浪费，而且会让前端重建图片 object URL、造成闪烁。前端
  `react/pin/update-order.ts::mergePinState` 把应答合并进手里那份 payload
  （直接整份替换会把内容与 `canSave` 抹成 undefined，`pin-gestures.test.js` 钉住了这点）。

**打开面板时的图片条目**

- **列表行不再取原图。** 新增 `get_clip_thumbnail` 命令：后端用 `image` crate 的
  `thumbnail()` 快路径把图缩到最长边 128 px 再交出去（行里那格是 48 CSS px，
  2× 屏上 96 物理像素）。此前两个列表渲染器都调 `get_clip_image`，于是为了画 48×48
  要把库里存的原图（一张全屏截图 2560×1600 / 几 MB）整份送进 webview 再全尺寸解码一次，
  一次开面板十几个图片条目就是几十 MB IPC 加十几次 PNG 解码，全落在 webview 那一个线程上。
  缩完一条几 KB，base64 那 33% 的膨胀也就无所谓了，不必为它改二进制 IPC。
  预览面板照旧取原图（缩略图会糊），这条由回归断言钉住。
- 缩略图结果按 id 缓存（进程级 FIFO，64 条，`ThumbnailCache`）：缩一次要解一遍原图，
  而同一条记录会反复出现在每次打开的列表里。`clips.id` 自增不复用、内容不可变，
  所以这个缓存永不失效。
- `get_clip_image` 改成 `async`：同步命令跑在 GTK 主线程上，而它要读一个几 MB 的 blob
  再 base64 编一遍。函数体里没有 `.await`，`MutexGuard` 不跨让点。

**其它**

- **截图点对钩时少解一遍全屏 PNG。** `Copy` 分支以前解码两次：一次给剪贴板、一次给来源登记。
  现在解一次，两边共用同一份像素。登记方收的是新的 `PinFingerprint`（宽高 + 已经算好的摘要），
  所以既不用再解码、也不用复制那 16 MB 像素，同时保持"复制成功之后才登记"的顺序
  （复制失败就登记，只会让将来某张碰巧一样的图错位）。
- **`PinOriginRegistry::lookup` 先比宽高再解码。** 尺寸单独存一份，只读 PNG 文件头就能判定；
  没有任何登记项的尺寸对得上时直接返回，省掉整张解码。
  `the_size_prefilter_never_hides_a_real_match` 钉住这个预筛不会漏掉真匹配。
- **覆盖层的 payload 与底图改成并行请求。** 两个 effect 都只依赖窗口 label，铺画布放在
  第三个 effect 里等两边到齐。像素是这两次里慢的那个（16 MB），串起来等于把它的往返
  白加在覆盖层出现之前。
- `image_io.rs` 解码后用 `into_rgba8` 而不是 `to_rgba8`：PNG 常见就是 RGBA8，
  前者原地接管缓冲区，后者要再拷一份 16 MB。
- **删掉两处白算的图片 skip hash**（`pin/commands.rs::copy_pin` 与
  `commands/clipboard.rs` 的图片分支）。watcher 哈希的是**它自己**从剪贴板 RGBA
  重新编出来的 PNG，和写入方手上那串字节几乎不可能相同，所以这两次全图 sha256
  永远匹配不上、纯属白算。文本那几路能生效是因为两边哈希的是同一串字节。
  后果只是这张图会被顶到历史最前面——`insert_clip` 按哈希去重，不会多存一份；
  两处都写了注释说明，免得有人"修好"它。
  （**没有**改成按像素哈希：watcher 手上确实有 RGBA，但哈希 16 MB 比哈希 2 MB 的 PNG
  贵约 8 倍，而且换哈希基准会让库里已有的图片全部对不上、悄悄破坏去重。）
- 顺手改掉一句错的注释：`get_capture_frame` 是**零编码**，但不是零拷贝——
  `InvokeResponseBody::Raw` 要 `Vec<u8>`，而帧还得留在会话里给选区翻译用，
  所以那一次 16 MB memcpy 去不掉（实测 2 ms 上下）。`docs/capture-linux.md`
  §3.1 的耗时表里"后端交付底图"从 `~0 ms` 改为 `~2 ms`。

### 📄 文档

- `docs/capture-linux.md` 新增 §3.1「从快捷键到覆盖层出现，时间花在哪」（优化前后的分段对照表、
  523 ms 的 gnome-shell 拍照为什么是地板、还剩下的那个可选优化为什么没做）与
  §3.2「冻结帧像素怎么送进覆盖层」（RGBA8 契约、为什么原始字节必须自己核对长度、
  为什么别改回 base64、payload 与底图为什么必须并行请求）。
- `docs/capture-linux.md` §1 新增「`PlaceWindow` 是每帧热路径，而且跑在主线程上」：
  前置检查缓存的失效规则、D-Bus 连接复用、`update_pin` 应答为什么不带图片。
  `docs/architecture.md` 的 `dbus.rs` / `capture/shell_extension.rs` / `pin/` 三行同步补上
  连接复用、摆位探测缓存与 `PinFingerprint`，并新增一行写 `update_pin` 的应答契约。
- 新增 [docs/capture-linux.md](docs/capture-linux.md)：**每个窗口的大小能不能拿到**的系统 API 调研结论
  （X11/xcb 能；GNOME Wayland 只能枚举 XWayland 客户端；`wlr-foreign-toplevel-management` 只有标题没有几何；
  `org.gnome.Shell.Screenshot` 对普通应用 `AccessDenied`），三套坐标空间的换算规则、
  覆盖层摆放为什么必须交给合成器、以及快速选区的交互约定。
- `docs/capture-linux.md` 补齐自带 Shell 扩展这条路：被排除的接口逐条列出实测结论、
  扩展为什么只装用户目录、装了必须注销而卸载即时、令牌的威胁模型（挡得住谁、挡不住谁）、
  堆叠顺序为什么不能用面积近似，以及"速选一个被部分遮住的窗口会包含遮挡者像素"这个已知取舍。
- `docs/capture-linux.md` 补上贴图窗口这一路：§1 新增「同一条限制也卡住贴图窗口」
  （`set_always_on_top` 同样是空操作、`show → set_focus → PlaceWindow` 的顺序为什么不能改、
  尺寸为什么留在客户端、`window_marker` 是两侧共享的查找键）、§2.1 的四个方法与协议 v3
  及"抬版必须三处一起抬 + 注销才生效"、威胁模型里 `PlaceWindow` 的 `pid` 是限定作用域而非安全边界、
  §4 新增选区坐标要加 `logicalX/logicalY` 与「窗口位置 = 原始矩形 − `SHADOW_GUTTER`」两条换算规则、
  §6 新增贴图的人工验收清单（摆位/尺寸、置顶、捏合、拖动不选中，以及验收前必须先注销重登）。
- `docs/capture-linux.md` 新增 §3「冻结帧走哪个后端」：五个后端的先后顺序及其理由、
  Portal 授权对话框只允许聚焦应用弹出这条实测结论、app id 来自 systemd scope、
  Portal 会往图片目录写文件、以及 `ReloadExtension` 已废弃因此存在 `stale` 状态。

## v0.1.17

自 v0.1.16 起共 119 个提交。这一版把 Clippy 从"剪贴板历史"扩成"剪贴板 + 截图 + 翻译"三条主线，
并按功能边界重写了后端与前端的模块划分。

### ✨ 新功能

**自动粘贴（一次授权）**
- X11：记录原活动窗口 → 隐藏 Clippy → 恢复并确认焦点 → 注入 `Ctrl+V`。
- Wayland：RemoteDesktop Portal 会话复用 `persist_mode=2` 与 0600 restore token，不用每次重新授权。
- 任一环节失败只回退到"内容已在剪贴板"，绝不盲注按键。

**截图工作流**
- 快捷键唤起多显示器冻结帧覆盖层：窗口命中速选、选区移动、八方向缩放。
- 选区提交后默认直接进图片编辑器（`capture_commit_action`，松手时按住 `Alt` 可临时留在工具条）；工具条支持 Copy / Save / Pin / Edit / OCR / 选区翻译。
- 编辑器窗口按截图尺寸开窗（物理像素按 `scale_factor` 折算 + chrome 占位，夹在最小尺寸与工作区之间），小选区可上采样到 3 倍，不再是大窗里的一小块。
- 图片编辑器 16 个标注工具，按选择 / 绘制 / 效果三组：裁剪、对象选择、橡皮、钢笔、荧光笔、矩形、椭圆、直线、箭头、测量、文字、高亮块、模糊、马赛克、聚光灯、放大镜；含图像调整与撤销/重做。
- 截图保存目录与文件名模板可配置（`{prefix} {date} {time} {unix} {seq}`），另存为走系统对话框，同名追加序号不覆盖。

**贴图（Pin）**
- 剪贴板条目、截图结果共用 `PinManager` 与 React 控件：首帧就绪后显示、缩放、透明度、锁定位置、复制、保存、转入编辑器，销毁时统一清理资源。

**翻译**
- 六个服务：LibreTranslate-compatible、OpenAI-compatible、DeepL、Google、Bing、有道；每个服务都有官方 API 与未配置凭据时的非官方 web 回退两条路径，端点一律过白名单校验。
- 启用的服务并行翻译（各自 `spawn_blocking`），单服务失败只影响自己那张结果卡并可单独重试。
- 文本本来就是目标语言时按备选语言换向，不再出现"英文翻成英文"；实际使用的目标语言随结果返回。
- 译文写入 SQLite（条目 + 服务 + 目标语言 + 原文哈希，全库上限 500 条），重选条目时回填并标记 "Saved earlier"；设置页有"清空已保存的译文"入口。
- 朗读原文与译文（dictvoice）：音频由 Rust 取回后以 data URL 播放，webview 不直接请求第三方主机。
- 图片翻译只把本地 OCR 文本发出去，不上传原图。

**编解码侧栏（`` ` `` 打开）**
- 22 个操作：Base64、URL、HTML 实体、Unicode、Hex、JWT 解析、URL 解析、时间戳与日期互转、进制转换、MD5、ROT13 等。
- 显式收藏（星星两态图标，写 `localStorage`），常用操作由用户自己定，不用 MRU 冲掉。
- 一次产出多个类别的操作（时间戳的 Local/UTC/ISO、进制四种写法、URL 各段、JWT 的 Header/Payload）渲染成键值对按钮：点键只复制键，点值只复制值，整段复制仍走工具条。

**预览与内容识别**
- 内容类型判定收口到 `js/preview/classify.js` 的有序规则表，结果只显示在预览面板 badge 上；列表行不再显示类型，不会再出现"主栏 HTML、侧栏 YAML"的自相矛盾。
- 覆盖 URL 卡片、JSON、JWT、可逆编码、哈希、加密内容、颜色、时间戳、UUID、IP、邮箱、MAC、cron、日期、semver、进制、渐变、数据大小、正则、坐标、MIME、数学表达式、HTTP 状态码，判不出来再走 Markdown / 代码高亮 / 富文本 / 纯文本。

**其它**
- 托盘菜单与原生窗口标题按界面语言本地化（`apps/legacy-tauri/native/src/i18n.rs`，解析规则与前端一致）。
- 主窗口记忆显示位置；快捷键可在设置页录制，注册失败按动作给出可操作提示，并能检测桌面级占用与 Clippy 内部自冲突。

### 🐛 修复

- **hex 摘要被标成 BASE64**：`atob`/hex 解出的是 Latin-1 字节串，旧的可读性判断把 `0xA0-0xFF` 全算成正常字符，随机字节过得去阈值，于是 MD5 被 `encoding` 规则抢走并显示成乱码。改为先严格校验 UTF-8（`TextDecoder({ fatal: true })`）再判可打印比例；hex 分支按长度排除摘要的黑名单一并删掉，正好 16/20/32/64 字节的 hex 编码文本不再被误判成摘要。顺带修掉 UTF-8 内容被按 Latin-1 显示成乱码。
- **GNOME 自定义快捷键被覆盖**：条目路径不再写死 `custom0/1/2`（先到先得，很可能是用户自己的快捷键），改为按 command 认领并原地复用，认不出来才取未占用编号。
- **一个键位被占用连坐另外两个**：X11 改为逐个动作 `register`，不再用全有或全无的 `register_multiple`；注册、保存和录制结束恢复三条路径都按动作记账，全部失败才把状态退回"已暂停"。
- **codec 收藏把 `localStorage` 的值拼进 CSS 选择器**：带引号的脏值让 `querySelector` 抛错，而 `codec.init()` 排在列表初始化之前，抛一次异常整个主窗口就初始化不完。改为遍历比对，并剔掉已不存在的操作后回写自愈。
- **一次 `Esc` 同时收下拉和关侧栏**，输入框内容跟着一起没了：内层控件消费掉的键必须 `stopPropagation()`。
- **`Shift+Tab` 在翻译面板聚焦不上时是死胡同**（按钮 disabled 或面板 render 成 null 时照样 `preventDefault`）：改成聚焦成功才拦，否则把键还给浏览器。
- **删除与插入缺事务**：`insert_clip` / `delete_clip` / `clear_history` / `delete_entries` 的 FTS 清理、主表删除与译文删除各自独立执行，中途失败会留下"搜得到但已不存在"的 FTS 幽灵行或删不掉的译文（后者违反"删条目会一并删掉译文"的隐私承诺）。四处统一用事务包住。
- **开预览会改变列表可见行数**：撤销"预览打开时窗口加高"，主窗口高度对所有面板组合恒定 500，翻译区靠 `max-height` 与自身滚动落位。
- **翻译区遮挡预览**：`#translation-react-root` 补 `.translation-host`（flex 列 + `min-height: 0` + `max-height`），百分比 `max-height` 才有确定的包含块。
- **主窗口打开原生下拉像是崩了**：WebKitGTK 的原生 `<select>` 弹窗是独立 GTK 窗口，一打开 webview 就失焦、无边框窗口随即隐藏。主窗口最后一个 `<select>` 换成 `custom-select`，并锁定 `<select>` 数量为 0。
- **侧栏打开后字母键仍在驱动列表**：键盘归属改为按焦点位置单点解析（`codec > search > translation > list`）；方向键与 `ws` 在列表模式下始终归列表，进翻译区必须显式 `Shift+Tab`；预览或 codec 打开时豁免失焦隐藏。
- **快速切换 codec 操作时旧结果覆盖新结果**：执行加代次门控。
- **快捷键注册失败被静默吞掉**：失败记账在后端，`get_shortcut_failures` 可随时读取，启动期早于设置页监听的失败也能显示。
- **翻译历史回填过于频繁**：加防抖与面板可见性门控，列表连按上下键只查停下的那条。
- **Portal restore token 被误删**：引入授权阶段状态机，只有 token 确实被 Portal 消费过才在失败后删除，否则下次又要重新弹授权。
- **翻译错误不可行动**：4xx 响应限读 4 KiB 正文用于归类，把"缺少/无效 key"从不透明的 `http_status` 里还原出来；5xx 正文一律不读，网关错误页不会被误判成凭据问题。
- **AppImage 签名步骤在 release runner 上必挂**：`finalize-appimage.sh` 写死 `cargo tauri signer sign`，而 runner 上只有 tauri-action 自带的 CLI 和 `src/` 锁定的 npm CLI，没有 cargo-tauri，重封装成功后紧接着 `no such command: tauri`。改为优先用仓库锁定的 npm CLI、其次 cargo-tauri，并在签名后校验 `.sig` 真的产出（CLI 有 exit 0 但不出签名的路径，那会让 updater 静默拿不到签名）。
- **构建钩子依赖固定 cwd**：`beforeDevCommand` / `beforeBuildCommand` 写死 `cd ../src`，用 `npx tauri` 从仓库根启动时直接 `can't cd to ../src`。改成两种 cwd 都成立。
- 截图动作失败后释放会话、按代次清理待编辑缓存、动作完成后恢复源窗口；Pin 丢弃乱序 IPC 响应；收藏面板差量行节点重排；陈旧列表请求不再覆盖新状态；显式文本复制语义统一；设置窗口关闭时恢复全局快捷键；AppImage 图标链接可移植。

### 🏗 架构

- 前端 IPC 收口到严格类型化的 `src/js/api.ts` + `ipc-types.ts`，结构测试守卫其它模块不得直接碰 Tauri；主列表与翻译面板迁到 React/TS 功能岛（`src/react/main/`），Pin 与截图编辑器同样是隔离功能岛。
- Rust IPC 命令按剪贴板、设置、tmux、截图、OCR、URL 元数据、编辑器拆分；存储维护/统计/URL 缓存、自动粘贴的 Portal/X11/token、截图入口与平台 fallback、剪贴板 watcher 的主轮询/内容分类/写入重试/tmux 监听各自独立。
- 错误全面类型化：`PasteError` / `PinError` / `CaptureError` 与既有 `StorageError` / `TranslationError` 一起提供稳定 `code()`，日志标识统一为 `domain.code`，对前端返回的文案逐字不变。
- 日志区分真实故障与预期路径：Wayland 首次未授权、翻译请求被新请求取代、快捷键连按撞上进行中的截图会话降为 info。
- 统一的阻塞 HTTP 层：超时、禁重定向、1 MiB 上限、单次重试与错误归一只有一处实现。
- 服务显示名与默认端点抽到 `src/js/translation-providers.ts`，设置页 / 主面板 / 选区翻译共用。
- 配置 v1 → v2 迁移：单个 `translation_provider/endpoint/model` 改成 `translation_services` 列表，迁移后立刻回写；端点与当年默认值相同则清空，不把旧默认地址永久钉住。

### 🔒 安全

- 翻译 API key 只写系统 Secret Service，没有明文回退；双字段服务（有道）用 `{provider}` 与 `{provider}.secret` 两条记录，只填一半在设置页就拒绝。凭据结构不实现 `Debug`/`Serialize`，不会进日志或跨 IPC。
- 敏感条目在 Rust 内容选择阶段拒绝翻译，朗读走同一条路径因此同样被拒绝。
- 本地数据目录 `0700`，配置、数据库、WAL/SHM 与 Portal restore token `0600`，启动时修复旧文件的宽松权限；restore token 不进普通配置。
- 用户文本只经 React 文本节点或 `textContent` 进 DOM，富文本只走严格 DOMPurify；数学预览改用受限递归下降解析器，HTML 实体解码不再动态执行。
- URL 元数据只访问无凭据 HTTP(S)，拒绝私有/保留 IP 与私有 DNS 解析、关闭重定向，5 秒超时与 1 MiB 上限。
- Portal 交互式截图只由用户动作开启；授权失败会关闭会话；GNOME Shell 临时截图使用私有权限并在错误路径清理。
- 依赖：DOMPurify 3.4.13，Vite/Vitest/jsdom 升到无已知漏洞版本，移除未使用的 sharp。

### ⚡ 性能

- criterion 基线覆盖截图编解码、剪贴板扫描与搜索（`apps/legacy-tauri/native/benches/`，经 `bench_support.rs` 调用生产代码，不复制实现）；门禁只编译不运行，数字见 `docs/bench-baseline.md`。
- 截图内存占用与拖拽卡顿优化；`[profile.bench]` 关掉 release 的 fat LTO。

### 🧪 测试与门禁

- Rust 237 项测试；前端 Vitest 35 files / 605 tests；`./scripts/ci-local.sh` 依次跑 fmt / check / clippy / test、锁文件安装、TypeScript、Vitest、DOM/Xvfb smoke、Canvas 导出像素 smoke、主窗口布局像素 smoke 和 Vite build（11 通过 / 0 失败 / 1 跳过，跳过项是需显式开启的 AppImage 可视 smoke）。
- 两个真实浏览器像素 smoke：Canvas 导出与主窗口布局几何（jsdom 没有布局引擎，量不出遮挡）。
- 结构守卫把"改错了不会报错、只会悄悄退化"的问题钉住：构建钩子的 cwd 无关性、主窗口 `<select>` 为 0、codec 操作必须挂 `data-i18n`、列表行不写类型标签、源码里写死的 i18n key 必须存在于两个 locale、release notes 的下载后缀必须等于构建矩阵的 label（否则发布页挂死链）。
- `@tauri-apps/cli` 进 `src/` 的 devDependencies 并锁进 lockfile，`cargo tauri` 与 `npx tauri` 同版本，构建不再依赖 npx 缓存。

### ⚠️ 升级说明

- **恢复 Ubuntu 22.04 构建**：Linux 默认目标固定使用 Jammy 可编译的截图依赖，不再把需要新版
  PipeWire 头文件的 `xcap 0.9` Linux 后端放入默认依赖图；较新 Linux 仍可从源码显式启用
  `linux-pipewire` 增强。发布产物使用 `ubuntu22` 后缀，并保留 updater 使用的无后缀 AppImage。
- 配置会自动从 v1 迁移到 v2（翻译服务列表）并回写，无需手工编辑；旧的单服务配置保留原有端点与模型。
- 翻译需要自己配置服务凭据；未配置凭据时部分服务走非官方 web 端点，设置页对这些服务标注"随时可能失效"。
- OCR 需单独安装 tesseract：`sudo apt install tesseract-ocr tesseract-ocr-chi-sim`。
- Wayland 下自动粘贴首次仍需确认一次 Portal 授权；桌面是否允许静默恢复取决于桌面环境。

## v0.1.16

### ✨ 新功能
- **搜索体验优化**：短输入（<3字符）走 LIKE 子串匹配，长输入走 FTS5 prefix + LIKE 合并，覆盖 `text_content` 和 `ocr_text`
- **FTS 索引自动修复**：初始化时执行一次 FTS rebuild，修复旧库索引缺失
- **select_clip 置顶**：点击列表条目时自动更新 `created_at` 并移动到首位

### 🐛 修复
- **剪贴板搜索单字母无结果**：旧实现用 FTS5 phrase query 精确匹配，短输入无法命中；改为 LIKE 模糊搜索
- **重复复制不置顶**：watcher 的 `last_hash` 在 skip 检查前更新，导致 select_clip 后外部重复制被跳过；移动 `last_hash` 更新到 skip 检查之后
- **select_clip 不移动到首位**：`select_clip` 仅写剪贴板不更新 `created_at`，添加 `touch_clip()` + `clip-added` 事件通知前端
- **前端重复条目**：`prependClip` 未检查已有条目，重复内容会叠加；添加 `findIndex` + `splice` 去重逻辑

### 🧪 测试
- **Rust 22 测试 + 前端 306 测试全部通过**
- 新增 8 个后端搜索测试（单字母、前缀、中文、OCR、特殊字符、收藏过滤、FTS 修复、touch_clip）

## v0.1.15

### 🐛 修复
- **AppImage Wayland 兼容性修复**：移除 linuxdeploy-plugin-gtk 强制注入的 `GDK_BACKEND=x11`，恢复 Wayland 下页面渲染和托盘图标功能
- **Wayland 检测逻辑统一**：`is_wayland()` 同时检查 `WAYLAND_DISPLAY` 和 `XDG_SESSION_TYPE`，确保 XWayland 混合环境正确识别

### 🏗 架构
- Linux-only 依赖（webkit2gtk、zbus、enigo、inotify）移至 `[target.'cfg(target_os = "linux")'.dependencies]` 平台守卫
- `enableGTKAppId: true` 确保 Wayland 下 GTK app_id 正确设置

### 🧪 测试
- **Rust 15 测试 + 前端 303 测试全部通过**

---

## v0.1.14

### ✨ 新功能
- **tmux copy-pipe 即时捕获**：使用 `copy-pipe-and-cancel` 将 tmux copy-mode 复制内容直接管道写入文件，彻底解决"延迟一拍"问题（之前 `after-copy-mode` hook 中 `save-buffer` 获取的是上一次的 buffer）
- **inotify 事件驱动监听**：替换 500ms 文件轮询为 inotify `CLOSE_WRITE|MOVED_TO|CREATE` 事件驱动，零延迟捕获
- **copy-pipe 绑定自动验证**：每 ~60s 检查绑定完整性，丢失时自动重建
- **i18n 补全**：设置面板 tmux 捕获和统计面板的中英文翻译

### 🐛 修复
- `teardown_tmux_hook` 中 Enter 键恢复值从 `cancel` 改为 `copy-selection-and-cancel`（修复关闭 tmux 捕获后 Enter 键不复制的 bug）
- 设置面板 tmux/统计区域中文不显示（i18n.js 缺失 11 个翻译 key）

### 🏗 架构
- 新增 `start_tmux_watcher()` 独立线程（inotify + libc::poll 1s 超时）
- 主线程与 tmux 线程共享 `tmux_last_hash: Arc<Mutex<String>>` 防止重复捕获
- `setup_tmux_hook()` 绑定 vi/emacs copy-mode 的 y/Enter/MouseDragEnd1Pane
- `after-copy-mode` hook 保留为兜底（`sleep 0.1` + `save-buffer`）
- 新增依赖：`inotify = "0.11"`、`libc = "0.2"`

### 🧪 测试
- **303 测试全部通过**（9 测试文件）
- 新增 i18n.test.js：9 个测试覆盖翻译完整性、参数插值、DOM 应用

---

## v0.1.13

### ✨ 新功能
- **数字键直选**：按 1-9/0 直接选中前 10 条并粘贴，无需方向键导航
- **敏感内容自动检测**：识别 16 种 Token 前缀（OpenAI sk-、GitHub ghp_/gho_、AWS AKIA、JWT eyJ、Slack xox 等）+ password/secret 关键字模式，🔒 标记 + 5 分钟自动清理（收藏条目豁免）
- **URL 智能预览**：纯 URL 文本自动渲染 OG 元数据卡片（favicon、标题、描述、站名），SQLite 7 天缓存，ureq HTTP 5s 超时
- **JSON 格式化预览**：自动检测 JSON 内容并格式化展示
- **剪贴板统计面板**：显示总条目数、收藏数、文本/图片/文件比例
- **智能编码检测**：自动识别 URL 编码、HTML 实体、Unicode 转义、Base64、Hex 编码并提供解码按钮
- **加密内容检测**：识别哈希值（MD5/SHA/CRC32）和加密文本（OpenSSL/PGP/SSH/Age/JWE）
- **29 种内容自动检测**：颜色值、时间戳、UUID、IP 地址、邮箱、MAC 地址、Cron 表达式、日期字符串、语义版本号、进制数、CSS 渐变、数据大小、正则表达式、坐标、MIME 类型、数学表达式、HTTP 状态码
- **编解码面板**：左侧面板（` 键切换），21 种操作 — Base64/URL/HTML/Unicode/Hex/ROT13/MD5/SHA/JSON/JWT/URL解析/时间戳/进制转换，Smart Detection 自动推荐、方向交换、输入输出交换、最近使用追踪

### ⚡ 性能优化
- **内存优化 P0**：WebKit CacheModel::DocumentViewer、clear_cache on hide、禁用 GPU/WebGL/WebAudio/Media/PageCache/SmoothScrolling
- **内存优化 P1**：preview-panel 延迟加载 hljs/marked/DOMPurify（首次预览时初始化）
- **内存优化 P2**：缩略图缓存 FIFO 上限 50、窗口 blur 时释放预览内容
- **Cargo release profile**：strip=true, lto=true, codegen-units=1, opt-level="s", panic="abort"

### 🔒 安全
- **深度安全加固**：FTS5 注入防护、SSRF URL 白名单、XSS 转义
- **isMathExpr 沙箱**：Function() 求值限制为纯数字+运算符，禁止标识符

### 🏗 架构
- 新增 `is_sensitive` 字段（SQLite 迁移 + 向后兼容）
- 新增 `url_meta_cache` 表（URL/title/description/favicon/site_name/fetched_at）
- 新增 `purge_expired_sensitive()` 定时清理（watcher 每 ~30s 检查一次）
- 新增 `fetch_url_meta` IPC 命令（ureq v3 + regex-lite OG 解析）
- 新增 `set_codec_visible` IPC 命令 + 动态窗口宽度计算（380/780/1180px）
- preview-panel 29 种检测管线（1900+ 行），__test__ 导出 33 个函数
- codec.js 模块（430 行），__test__ 导出 8 个函数
- 新增依赖：`ureq = "3"`、`regex-lite = "0.1"`

### 🧪 测试
- **294 测试全部通过**（8 测试文件）
- preview-detection: 193 测试覆盖 29 种检测类型
- codec: 48 测试覆盖 21 种编解码操作 + MD5 向量验证

### 🐛 修复
- isReadable 国际化：检测字符范围扩展支持 CJK
- base64url 解码 UTF-8 正确处理
- IPv6 严格验证
- hexToBytes 边界检查
- OpenSSL PBKDF2 密钥派生修复

### 🎨 UI
- 敏感条目列表行淡化显示 + 🔒 前缀
- URL 预览卡片样式（favicon/标题/描述/站名/链接）
- 编解码面板左侧布局 + Smart Detection 提示条

## v0.1.12

### ✨ 新功能
- 设置页 OCR 管理：开关 toggle、tesseract 依赖状态实时检测（绿/红指示灯）、一键安装按钮
- OCR 结果模式自定义下拉框：主题适配配色、键盘导航（Arrow/Enter/Escape）
- pkexec 安装取消检测：用户取消授权不再显示"安装失败"提示

### 🐛 修复
- dev 模式下自启动开关不再被 disabled，改为 i18n 文字提示

### 🏗 架构
- OCR 从 leptess 编译时链接改为 tesseract CLI 子进程，解决跨 Ubuntu 版本 SONAME 不兼容
- deb 包 recommends 添加 tesseract-ocr、tesseract-ocr-chi-sim

### 📝 文档
- README/README.zh-CN 添加 OCR 可选安装说明和自编译提示

## v0.1.11

### 🏗 架构
- OCR: 移除 leptess 编译时链接，改用 tesseract CLI 子进程调用
- deb depends 清空，recommends 添加 tesseract-ocr

## v0.1.10

### 🐛 修复
- hljs 缓存无限增长：添加 HLJS_CACHE_MAX=200 上限，超限时清理最早一半条目
- getClipDetail 异步竞态：回调中校验 _currentClipId，防止旧请求覆盖新内容
- removeClip 清空列表时未通知预览面板：空列表触发 _onFocusChange(null)
- 清理已删除的删除确认 CSS 残留（.danger-confirm / .clip-row-action-confirm）

### 📝 文档
- 重写中英文 README：精简结构，添加 4 张截图展示

## v0.1.9

### ✨ 新功能
- 收藏列表独立数据源：收藏和全部列表使用独立数组，避免误删和性能问题
- 国际化：预览面板硬编码字符串接入 i18n（富文本/图片加载失败）

### ⚡ 性能优化
- cleanup_old_entries 消除 N+1 查询：批量 SELECT + 批量 FTS 删除
- render() 差量更新：ID 序列不变时复用 DOM 行，只更新焦点/按钮状态
- 图片缩略图内存缓存（_thumbCache Map）
- hljs 语言检测结果缓存（_hljsCache Map，按 content_hash）

### 🎨 UI 改进
- 行内容竖直居中（align-items: center）
- 省略图标（⋯）选中时不再收回，操作按钮覆盖显示
- 收藏模式操作按钮移至左侧，←/A 展开，与全部模式对称

## v0.1.8

### ✨ 新功能
- 富文本预览面板：支持 HTML 富文本、Markdown 渲染、代码语法高亮（21 种语言）
- 智能内容检测：评分制 Markdown 识别 + hljs 代码检测（阈值 5）
- HTML 剪贴板支持：完整的 HTML 复制/粘贴管道
- 预览面板按需加载 html_content（`get_clip_detail` IPC），列表不再传输大体积 HTML
- 6 套主题适配的语法高亮配色（light/dark/nord/solarized-light/rose/midnight）

### 🔒 安全
- CSP 收紧：移除 img-src/media-src 中的 `https: http:`
- 预览面板拦截所有 `<a>` 链接点击，防止 webview 导航
- DOMPurify 白名单净化 HTML，40+ 允许标签，禁止 script/iframe/form
- renderCode 和 marked renderer 输出均经 DOMPurify 处理
- inline style 清理扩展：移除 position/z-index/opacity

### 🐛 修复
- 鼠标悬浮切换行时同步更新预览面板
- restoreRender 后同步更新预览面板
- HTML 条目无纯文本时自动 strip tags 作为 FTS 搜索回退
- HTML 行预览显示 `[富文本]` 而非原始标签
- select_clip HTML 分支 alt_text 为空时回退空串

### 🔧 技术变更
- 新增 `get_clip_detail` IPC 命令（按需加载含 html_content 的完整条目）
- get_clips SQL 不再返回 html_content，减少列表加载数据量
- 窗口尺寸提取为常量（WINDOW_WIDTH_DEFAULT/PREVIEW/HEIGHT）
- clipboard_watcher 新增 `strip_html_tags` 辅助函数

## v0.1.6

### ✨ 新功能
- 新增开机自启动功能，设置页添加 toggle 开关，切换即时生效
- deb 安装包更新检测：自动识别安装类型，deb 用户显示手动下载引导而非自动更新

### 🐛 修复
- 修复 deb 安装后 GNOME 桌面出现双图标的问题（通过 postinst 脚本创建 .desktop 符号链接）

### 🔧 技术变更
- 集成 tauri-plugin-autostart v2，支持 Linux 系统自启动
- 新增 deb 包 postinst/postrm 脚本，处理 GTK App ID 与 .desktop 文件名映射
- 新增 `get_install_type` IPC 命令，通过 APPIMAGE 环境变量判断安装类型

## v0.1.5

### 🐛 修复
- 更新弹窗 changelog 区域改为自适应高度，内容多时自动伸展可滚动
- Release 构建时传入 changelog 到 tauri-action，修复 updater latest.json notes 为空的问题

### 📄 文档
- 新增 CI/CD 文档（docs/CI.md），记录完整构建发布流程和发版检查清单

## v0.1.4

### 🎨 UI 图标全面升级
- 全套 Unicode/emoji 图标替换为 Lucide 风格 SVG 矢量图标
- 新增 `icons.js` 集中管理图标模块（search/clipboard/copy/star/starFill/trash/more）
- 收藏行星标从 CSS `content: "★"` 改为 SVG mask 方案，跟随主题色
- i18n action 标签移除 Unicode 图标前缀，图标与文字彻底分离

### 🐛 体验修复
- 操作按钮组改为绝对定位覆盖模式，不再推挤文本导致换行
- Esc 键分级处理：先收起操作按钮组 → 再关闭搜索框 → 最后关闭面板
- 搜索框打开时 Esc 不再直接关闭面板，而是先走三段式退出逻辑

### 🔧 技术变更
- i18n JSON 文件补齐 `empty.favorites`、`action.confirm`、`search.escHint` 三个缺失键
- CSS 按钮/触发器移除 `font-size`（SVG 图标不需要字体大小控制）
- 前端测试模板同步更新为 SVG 图标

## v0.1.3

### ✨ 新功能
- 选中条目自动粘贴：选中后写入剪贴板并通过 XTest 模拟 Ctrl+V 粘贴到前一活动窗口
- ESC 一键退出：面板内任何状态下按 ESC 立即隐藏面板

### 🐛 体验优化
- 面板打开时默认选中第一行（最新条目），无需额外操作
- 键盘导航期间鼠标悬浮不再抢夺焦点（需实际移动鼠标才激活行高亮）

### 🔧 技术变更
- 新增 `enigo` 依赖（x11rb 后端），用于 XTest 按键模拟
- ESC 隐藏面板改用 `@tauri-apps/api/window` 替代已废弃的 `window.__TAURI__`
- `releaseMemory()` / `restoreRender()` 重置焦点状态，确保面板每次打开焦点一致

## v0.1.1

### ⚡ 性能优化（运行时缓存）
- SQLite 启用 WAL 日志模式，提升并发读写性能
- 查询语句改用 `prepare_cached`，避免重复编译 SQL
- 剪贴板插入采用 UPSERT（ON CONFLICT）替代 try/catch 两步写入
- 历史清理改为批量 DELETE（IN 子句），减少逐条删除开销
- Linux 下设置 `MALLOC_ARENA_MAX=2`，降低 glibc 内存碎片
- 前端列表分页加载（PAGE_SIZE=30 + 滚动追加），替代一次性加载 200 条
- 行移动 / 列切换 / 展开收起 / 鼠标悬停改为 CSS class 差量更新，不再全量 render
- 新增 / 删除条目差量 DOM 操作（prepend / remove + idx 重编号）
- 窗口失焦时释放列表内存，聚焦时按需恢复（dirty flag 机制）

## v0.1.0

### ✨ 新功能
- 剪贴板实时监听（500ms 轮询，SHA-256 去重）
- SQLite 持久化存储 + FTS5 全文搜索
- 悬浮剪贴板面板（无边框置顶窗口，键盘导航）
- 系统托盘菜单（Open Clipboard / Settings / Quit）
- 全局快捷键动态注册（X11: tauri-plugin-global-shortcut; Wayland: gsettings + D-Bus）
- 收藏功能（收藏条目不受历史清理影响）
- 设置面板：快捷键录制、6 主题切换、历史上限、语言选择
- 主题化托盘图标（SVG 实时渲染，跟随主题色）
- 国际化支持（英文 / 中文 / 跟随系统）
- 召唤式搜索条 + segment tabs（全部/收藏）
