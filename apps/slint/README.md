# Clippy Slint

Clippy v2.0.2 采用 Slint 1.19.0。Linux x64 正式包和默认 QA 包使用 Skia 软件渲染，Windows、macOS 和默认开发构建使用 FemtoVG。
应用驻留在托盘，使用 SQLite/FTS 历史，支持原生截图、编辑、贴图工作区、长截图、OCR、翻译及区域录屏。
窗口、OCR 和媒体资源按需创建。v0.1.x Tauri 维护线位于 `apps/legacy-tauri/`。

```bash
cargo check -p clippy-slint
cargo test -p clippy-slint
cargo run -p clippy-slint --bin clippy-slint --features recording-playback-native
cargo run -p clippy-slint --bin clippy-slint-qa --features qa-build,recording-playback-native
```

生产入口固定使用现有平台身份。QA 入口是独立的 `clippy-slint-qa` 可执行文件，使用
`com.clippy.qa.slint` 安装身份；共享 UI 和应用装配只保留一份。Linux QA 包可用固定版本的
`cargo-packager` 验证：

```bash
cargo install cargo-packager --version 0.11.8 --locked
skia_env=$(bash scripts/prepare-slint-skia.sh "${XDG_CACHE_HOME:-$HOME/.cache}/clippy/skia")
export "$skia_env"
runtime_env=$(bash scripts/prepare-slint-appimage-runtime.sh "${XDG_CACHE_HOME:-$HOME/.cache}/clippy/appimage")
export "$runtime_env"
cargo build --locked --release -p clippy-slint --bin clippy-slint-qa --no-default-features \
  --features qa-build,linux-release
cargo build --locked --release --manifest-path apps/ocr-worker/Cargo.toml --target-dir target
python3 -B scripts/prepare-slint-ocr.py --worker target/release/clippy-ocr-worker
(cd apps/translate-worker && cargo build --locked --release --target-dir ../../target)
python3 -B scripts/prepare-slint-translate.py --worker target/release/clippy-translate-worker
cargo-packager --config apps/slint/Packager.qa.toml --formats deb,appimage
# 打包 .deb 后注入 postrm 以支持卸载清理按需下载的模型目录（保留历史库与配置）
bash scripts/inject-deb-postrm.sh target/packager/slint-qa/clippy-slint-qa_*_amd64.deb com.clippy.qa.slint
```

Linux 构建机用 Python 3 准备 OCR 与离线翻译运行库，用 `patchelf` 固定 AppImage 与 deb 共用的加载路径。
Linux 构建需安装 `libpulse-dev`。deb 声明 `libpulse0` 依赖，AppImage 包含 `libpulse.so.0`
及对应的运行库（并使用宿主 PipeWire 运行时）。朗读和有声回放都连接系统 PulseAudio 或 PipeWire-Pulse 服务。
Packager 配置直接读取已经构建的二进制和资源目录。Windows 的 Rust 编译同样在打包前执行，避免
shell hook 在扩展长度工作目录下把路径解析为 UNC。

QA 与正式版本有独立的数据目录、单实例和快捷键身份。Linux 使用 GNOME Mutter/PipeWire 或 X11
截图。安装包默认采用 `runtime-only` 分发：随包携带 `clippy-ocr-worker`（ONNX Runtime CPU 运行库）
与 `clippy-translate-worker`（CTranslate2 运行库）；PP-OCRv6 Small 检测/识别与行方向/整图方向模型
以及 Argos `en ↔ zh` 离线翻译模型按需在设置页下载到固定用户目录并校验 SHA-256（覆盖升级保留、卸载时按目录清理）。
检测输入长边上限为 1280 px，源图长边达到 1920 px 时用 1600 px 上限。原图裁片每批识别两行，CPU 会话关闭内存池。
整图分类只在首批文字框出现一致的旋转信号时执行。运行时无需 Python，也不包含 Tesseract fallback（源码调试如未下载 PP-OCRv6 模型且存在本机配置时另按设置页状态提示）。
正式包与 QA 包在录屏库原生播放 VP9 WebM 和 Clippy 旧版生成的 MJPEG AVI。文本发音使用内置原生音频播放。
真实平台验收以同一 SHA 上的 [Slint 真机 QA 记录](../../docs/native-qa.md#slint-v20-安装包验收)为准。

默认正式身份数据目录：Linux 为 `~/.local/share/com.clippy.app`，Windows 为 `%APPDATA%\com.clippy.app`，macOS 为 `~/Library/Application Support/com.clippy.desktop`。
本地下载与校验的 OCR 模型固定版本与摘要见 [模型清单](../../crates/clippy-ocr-protocol/models.json)；本地离线翻译模型摘要固定在 `crates/clippy-translate`。

Native QA 工作流使用 `linux-release` 复现正式包的渲染器、录屏和回放特性。Linux x64 可选 `linux_renderer_ab` 额外编入 FemtoVG。
对照包的 `QA-BUILD.txt` 标记
`renderer=femtovg+skia-software`。启动同一个 QA 二进制时可通过 `SLINT_BACKEND` 选择
`winit-femtovg` 或 `winit-skia-software`。

正式打包读取 `Packager.toml`，由 `scripts/slint-release.mjs` 保留旧版身份和二进制名，
并生成各系统的安装版本。Linux 使用 Debian 的 `~rc.1` 等排序规则。Windows 安装版本第三段
为 `patch * 100 + rank`，alpha、beta、rc 和正式版的 rank 依次增加。macOS 保留普通版本号，
构建号使用同一排序。包外的 `BUILD-INFO-*.json` 记录真实 SemVer、平台身份、渲染器、回放后端、OCR 运行库来源和产物哈希。
`OCR-BUNDLE.json` 记录签名前的资源摘要。macOS 打包后另外检查 worker 和运行库的签名。
正式入口首次启动在数据目录的 `before-slint-v0.2` 备份配置和现有 SQLite。正式发布草稿保留
三平台 QA 及旧版 updater 升级的验收空间。

桌面分发选用 Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0。
窗口内保留 `AboutSlint` 归属组件，QA 包同时携带完整的第三方许可文本。
