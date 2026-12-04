# Slint 平台接口与升级兼容

需求 ID `SLINT-PLATFORM-COMPAT-01`

## Goal

在 `dev-win` 收口 Slint 的平台兼容与数据升级，保留共享应用行为和各系统的原生生命周期。

## Requirements

- 应用层持有窗口、资料库与退出顺序。平台层持有显示器身份、系统托盘重连及旧版单实例协议。存储层持有分页、快照和敏感条目清理。发布工具负责版本、产物和签名资产之间的匹配。
- 正式入口通过平台单实例协议与已发布 Tauri 协调，同时持有数据目录锁。X11 的会话总线连接遇到地址不存在或拒绝连接时，先检查标准运行目录的总线。总线仍不可用时由数据目录锁负责互斥和唤醒。使用标准地址或仅使用数据目录锁启动的主实例立即打开面板，因为托盘仍无法使用原会话地址。Windows 更新助手在安装交接期间同样取得该保护。QA 使用独立身份和数据。
- Windows 通过可接收任务栏广播的窗口恢复托盘。macOS 与 Windows 按冻结时绑定的原生显示器 ID 重新打开连续采集，核对位置和像素尺寸。
- 升级备份保留普通历史、收藏和显式保存的 Pin 工作区，清理新旧快照中的非收藏敏感历史及失去所有引用的关联数据。历史变化后刷新已加载范围，按条目 ID 恢复浏览位置和选中项。
- Slint 发布草稿附带兼容旧客户端的签名更新资产。正式安装包启用原生录屏回放。Windows 的 SQLite 迁移断言和跨平台严格 Clippy 必须进入原有门禁。

## Acceptance Criteria

- 验证平台单实例交接、无会话总线的 X11 启动和唤醒、Windows 托盘通知接收、同型号显示器定位及布局变化。实际 Explorer 重启、macOS 双屏及安装过的旧二进制双向启动单独验收。
- 核对迁移快照的正文、FTS、收藏和私有权限。导入包含敏感历史与 Pin 共享图片修订的归档后，快照须清理这条历史，保留 Pin 的完整引用和原库。用超过 200 条的夹具验证刷新。
- 同一提交通过当前宿主适用的门禁和发布合同。安装包回放、签名更新、三平台原生 CI 和桌面 QA 分别绑定其实际证据。

## Out of Scope

正式签名发版、草稿晋升、生产更新渠道切换、用户桌面进程重启和系统权限配置。

## 已发行客户端边界

v0.1.21 使用 Tauri 单实例插件 2.4.1。Windows 与 Linux 的原生端点由系统排他登记。macOS 已发行插件先探测再绑定 Unix socket，绑定失败时可能继续启动。当前仓库构建的 Tauri 与 Slint 同时使用共享文件锁，在共同的数据目录排除这一竞态。原版安装包的极端并发启动需要单独验证。

## 验证记录

- Windows 原生通过共享 Rust 格式、全目标编译、严格 Clippy 和测试。WGC 通过 15 条，另通过同型号显示器选择、任务栏通知模拟和旧版 mutex 双向激活夹具。Slint 的 FemtoVG 与 QA 功能组合通过严格 Clippy 和 59 条测试，既有 Tesseract 测试忽略 1 条。旧宿主通过全目标 `cargo check`，测试辅助函数 `tempdir` 仍有一条既有的未使用警告。
- Windows Slint 默认配置通过全目标编译与严格 Clippy。默认与 `qa-build` 两组各通过 61 条测试，各忽略同一条既有 Tesseract 测试。正式包启用的 `recording-playback-native` 功能组合通过全目标严格 Clippy。
- `ci-windows.ps1` 原始结果为 9 步通过、2 步失败。补齐离线缓存后，同一 WGC 命令通过 15 条。独立音视频步骤停在 libvpx 源码构建，系统 curl 访问同一归档地址时复现 Schannel 凭据错误。复用 Slint 默认功能组合执行 `cargo test --locked -p clippy-slint -p clippy-media --lib -- --test-threads=1`，音视频共享库通过 433 条，Slint 通过 61 条并忽略同一条 Tesseract 测试。
- Ubuntu 22.04 WSL 的 `clippy-platform` 和 `clippy-storage` 通过全目标严格 Clippy 和测试，包含隔离 D-Bus 中的旧端点互斥与双向激活。Slint 的 FemtoVG 与 QA 功能组合也通过全目标严格 Clippy。
- `aarch64-apple-darwin` 的 `clippy-platform` 和 `clippy-media` 启用原生录音功能后通过全目标交叉 Clippy。
- 发布合同检查通过 11 条。确认发布任务使用的更新地址和公钥与 v0.1.21 相同。完整签名安装包升级与干净系统回放属于发布验收。
