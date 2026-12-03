# Clippy 平台能力与宿主边界

需求 ID `SLINT-PLATFORM-ARCH-01`

## Goal

让 Slint 按能力调用平台层，把系统接口、原生标识和生命周期交给相应后端。采用一致的判定和诊断，让维护者能定位同一功能在 Windows、Ubuntu 和 macOS 上的实现。

## Requirements

- 集中判定 Linux 会话和桌面。显式会话类型优先，分别记录 XWayland 的可用线索。诊断从平台层取得后端与能力状态，查询时不发起授权。
- 截图冻结后由平台层构造续采选区，保存各后端的原生来源。X11 对照 RandR 身份、输出成员与几何，布局变化时结束续采。Wayland 明确控制授权交接。Windows 取消操作唤醒等待 WGC 帧的线程。
- 保留公共能力入口和私有系统实现。Slint 宿主处理 Winit 窗口与生命周期。独立保存私有文件和目录的安全规则，使 SQLite 存储无需引入采集依赖。
- 兼容现有数据、截图和录屏入口。保留旧版单实例协议、托盘恢复、手动长截图授权及现有系统权限设置流程。

## Acceptance Criteria

- 测试显式 X11 与残留 Wayland 环境、纯 Wayland、XWayland 及无会话的判定。
- 测试同名显示器的独立标识、选区来源校验、X11 布局变化及连续读取取消。Windows 测试覆盖首帧等待，保留共享存储、旧版互斥和托盘广播的测试。
- 在原生 Windows 运行当前版本的完整门禁和可自动化功能测试。记录各套件及其配置，并将桌面、真实设备、安装包与同一 SHA 三平台 CI 验收分别列出。

## Out of Scope

正式签名发布、迁移既有数据家目录、替换既有安装器、重启用户桌面进程及修改用户的系统权限。

## 维护入口

| 改动范围 | 公共入口 | 后端或宿主 |
|---|---|---|
| 会话和诊断 | `session::current`、`capabilities::{Capabilities, WindowPickBackend, probe_tmux_version}` | Linux 环境判定、`zbus` Portal 版本属性与 tmux 探测。macOS 在诊断中预检系统权限 |
| 冻结画面与续采 | `capture::freeze_selection`、`CaptureOutput::select`、`RegionReader` | `capture/windows.rs`、`capture/macos.rs`、`capture/linux.rs` 及 X11、Mutter、wlroots、Portal 适配器 |
| 快捷键 | `shortcuts::{Shortcuts, probe_system_conflicts}` | 原生注册、GNOME 设置或 GlobalShortcuts Portal。设置写入、冲突探测和回滚由注册后端协调 |
| 剪贴板与自动粘贴 | `clipboard::{Clipboard, ClipboardWake}`、`paste::{Paste, PermissionState}` | Windows 序列号/Win32 通知、X11 selection、Wayland Portal 会话生命周期与 macOS 辅助功能预检 |
| 托盘恢复与窗口 | `tray_watcher::Watcher`、`apps/slint/src/app/host.rs` | Windows 任务栏广播、Linux SNI 监听。Slint 宿主统一封装 Winit、窗口置前聚焦、文件选择与托盘重建 |
| 私有文件和 SQLite | `clippy-private-files`、`clippy-storage` | Windows DACL 和 Unix 权限位。存储管理 schema、分页及备份 |

添加系统实现时从现有能力入口进入。后端处理原生标识、访问权限、线程和资源释放。Slint 负责用户操作和展示，录屏媒体层只消费画面、时间或不透明的音频来源。

X11 持续采集用同一连接读取区域，验证取图前后的 RandR 身份、成员和几何。发现变化后本次读取器停止交付画面。Wayland 在需要新授权时重新核对选中的显示器。Windows 的取消操作唤醒 WGC 帧队列，已进入驱动的系统调用按原生接口返回。

## 验证记录

- Windows x64 MSVC 使用 Rust 1.98.0。当前版 `scripts/ci-windows.ps1` 通过全部 11 项门禁。共享库通过 632 条测试，WGC 通过 16 条，默认和 QA 的 Slint 各通过 61 条，独立 A/V 与 WASAPI 通过 433 条。共享原生测试覆盖 DACL、旧版互斥的两种启动顺序、托盘重建消息、快捷键保存失败后的注册回滚及空闲采集取消。
- Windows 共享库默认忽略的三条剪贴板测试已在独立非交互窗口站全部通过。手动性能探针、配置真实 OCR 模型的探针和默认忽略的 Tesseract 条目保留各自的验收状态。
- Windows 启用正式包使用的 `recording-playback-native` 后，媒体通过 440 条，Slint 通过 60 条并忽略同一条 Tesseract 测试。旧 Tauri 宿主通过 Windows 全目标 `cargo check`，测试辅助函数 `tempdir` 仍有既有的未使用警告。
- Ubuntu 22.04 WSL 的平台、私有文件和存储通过严格 Clippy 与 139 条测试。Slint 的 FemtoVG 与 QA 组合通过全目标严格 Clippy。在隔离 Xvfb 中保留残留 Wayland 变量，实际验证 X11 剪贴板、冻结帧续采、移动虚拟 RandR 显示器后拒绝旧选区及最终取消。Portal 属性探测使用隔离 D-Bus 服务验证。
- macOS ARM64 通过平台和媒体录音配置的全目标交叉 Clippy。发布合同通过 11 条。vendored xcap 补丁校验通过，Windows 的 SQLite 存储依赖图无采集、剪贴板或快捷键后端。

## 桌面与发布验收

- Windows 实际 Explorer 重启、混合 DPI 多屏、真实录屏首帧与音频设备需要桌面复测。自动测试使用定向任务栏消息、合成帧和独立窗口站的剪贴板。
- Ubuntu 的实际合成器授权和撤销、macOS 同型号双屏及权限交互需要各自原生桌面复测。
- 干净系统的签名 NSIS/MSI 升级和回放、同一提交的远端三平台 CI 仍待记录。
