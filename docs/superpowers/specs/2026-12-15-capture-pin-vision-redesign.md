# A1/A2 工具栏与贴图重构、纯像素吸附与圆角、表格导出及原生公式识别（v2.1 · 已实现）

> 状态：已在分支 `feat/capture-pin-vision-v21` 落地实现，并经分支 `fix/capture-ocr-label-step-corner-bleed` 完成 UI、圆角去色边、原位贴图与无抖动编辑审阅收口。

## Goal
将 Clippy 的截屏覆盖层（A1）、贴图窗与图片查看编辑器（A2）收敛为统一的 `UnifiedAnnotationBar` 渐进交互架构，并补全跨平台纯像素局部吸附、窗口圆角识别与边缘去色边、纯等比原位贴图与拆离式无抖动编辑、本地一键隐码、Markdown/TSV 表格导出与空白格补识、以及无 WebView 纯 Rust 离线渲染的数学公式 LaTeX 识别窗（并支持多模态视觉模型与 Cloudflare Workers AI 透传）。

## Requirements
- **R1. 三端统一 `UnifiedAnnotationBar` & 连续粗细滑条 / 胶囊文字 / 快捷水印**：
  - Capture（A1）未激活绘制工具时保持单行极简胶囊（核心宽 `548px`），已移除 UI 工具栏中的步骤序号入口，点击工具按需展开情境子栏；历史操作 `撤销 / 重做`（`undo-cluster-w = 64px`）在存在历史时从右锚点向左伸展，核心按钮零横向抖动；动作尾区提供 `Recognize ▾`（统一精简为 **`OCR` / `QR` / `LaTeX`**，OCR 按钮与结果标识统一使用 `"OCR"`，靠底空间不足时自动向上翻转展开）与高亮蓝胶囊主按钮 `Copy`；分级 `Esc` 优先收起弹窗与文本输入后再清除工具或退出；`effect-pending`（马赛克渲染 / 一键隐码扫描期间）锁住工具切换与提交入口防竞态。
  - 三端工具栏统一采用连续可拖拽画笔粗细滑条与 `px` 实时读数（Capture `1..16px`、`UnifiedAnnotationBar` `1..24px`），废除离散 `S / M / L` 预设按钮。
  - Pin（非拆离停靠态）与 Viewer 的 `UnifiedAnnotationBar` 保持固定高度 `Row 2`（`30px`）消除选移/裁切工具切换时的画布纵向跳动，并在 `ViewerPane` 居中自适应容器宽度；轻量 `CanvasAdjustmentsPopover` 采用紧凑行高（`24px` 行高、`86px` 标签列宽）与 `ScrollView` 自适应边界以防遮挡底栏与主操作按钮，弹窗关闭或退出编辑时自动恢复键盘焦点。
  - 支持 `文字` 原位输入与可选胶囊底色 (`capsule`)。
  - 支持选区无损 `DocumentWatermark`（`off` / `corner` / `tiled`、可选自定义文本、默认关闭日期 `watermark-include-date = false`、透明度 `5%..=85%`）；水印文字默认全局留空，当文本与日期同时为空时不绘制任何水印，仅开启 `Date` 时绘制当日日期。
- **R2. 融合式样式选项浮窗、自动窗口圆角去色边与纯像素视觉子区域吸附**：
  - 将 `圆角 / 水印 / 自动吸附` 统一收敛至 Capture 工具栏第一行 `Style & options` 图标按钮及单一体积可控的融合样式浮窗（取消选区右上外侧独立悬空圆形按钮）；支持对齐窗口时通过四角 `38×38 px` L 型像素圆弧拟合自动探测窗口圆角 (`R0..R32`)、保留手动滑块，并在输出管线中通过 `decontaminate_window_corners` 清除透明圆角边缘的半透明桌面底色混入。
  - 在 `clippy-capture` 提供跨平台零权限纯像素视觉区域探测器，基于冻结帧四向边缘射线探测卡片/控件矩形，并支持用 `Tab` 在内层卡片与外层窗口之间切换。
- **R3. 一键本地敏感信息打码 (`Smart redact`)**：
  - Capture 遮罩/打码情境子栏提供 `Smart redact`（配 `CanvasIcons.redact` 图标与扫描态），利用本地 OCR 行框匹配 API Keys / Token / Email / Phone（过滤年份区间误报）/ 银行卡与 `KEY=VALUE` / 引号 JSON 键值右半区，仅遮盖敏感值部分并打包为单一可撤销原子事务（带代次与退窗回调清理保护）。
- **R4. A2 贴图窗净图区重构、纯等比原位贴图与拆离式无抖动编辑**：
  - 废除 `pins.slint` 38px 常驻右竖条与强制撑宽最小尺寸限制；闲置态呈紧致纯图（或文本）圆角卡片，Wayland 下 0px 常驻透明外框防误吞点击。
  - 通过 `PinOriginRegistry` 记录选区原位坐标与屏幕信息，`pin_layout` 在原始选区位置按 `1:1` 原始尺寸贴图；废除贴图内部 `content_scale` 裁切，改为窗口级纯等比缩放（受屏幕可用区约束），`0` 键重置回原尺寸原位，保留 `Ctrl/Cmd + 滚轮` 调透明度。
  - 鼠标悬停显示与截图栏视觉密度对齐的紧凑顶缘悬浮微条（含 `⋯` 溢出菜单保留锁尺寸/透明度/贴图工作台/保存可编辑副本）及右键菜单，二者在短贴图窗口内均由 `ScrollView` 限定高度防止裁切，退出弹窗或结束编辑时自动恢复键盘焦点。
  - X11 / Windows / macOS 及 GNOME Wayland（扩展 **v9** `PrepareWindowPlacement` / `GetWindows` / `St.Widget`）下开启图片编辑时，工具栏拆离为独立 `PinEditBarWindow`（`536×78`）与 `PinAdjustmentsWindow`（`312×212` / 水印展开 `278`，同步 `always-on-top: root.above`），主贴图窗尺寸与位置零跳变；仅纯非 GNOME Wayland 会话（如无窗口定位扩展的 wlroots / KWin）自动回退为同窗底部停靠编辑条（扩展底部 `chrome_h` / `84px` `edit-dock-overlay` 并屏蔽工具区误触发滚轮缩放），`EditableCanvas` 支持原位点击直接输入文本。
- **R5. OCR 表格布局还原、空白格检墨补识与 `ImageTextWindow` 工作区重构**：
  - `strict_table_probe` 支持多行换行跨 3+ 列复杂表格：严格区分列内断行间隔与跨列通道间隔，对同一列轨上的水平碎片段先行按列聚合再投票，并折叠垂直居中对齐的多行首列表头行；`TableGrid` 空白格检墨增加已有识别框重叠率（>=15% 格 / >=25% 框）跳过与噪声过滤，并修复补识重裁 `crop_imm` 宽高传参错位及贴边坐标边界保护；复识复用单一 Tokio 运行时。
  - 重构 `ImageTextWindow` 交互架构：修正标题栏语义图标与简洁状态副标题，画布框线默认淡化并支持悬停高亮与底缘紧凑浮条（`Hide boxes / Select all / Clear / Overlay`），右侧工作区改为 `Text`（可编辑 `TextEdit`，始终保留原文不泄漏译文）/ `Table`（原生 `RichDocumentView` 结构化表格）/ `Translation`（完整译文 `ScrollView`，翻译失败无历史时自动退回正文页）分段视图，配合底部单行明确主从动作栏（`Copy / Copy Markdown` + `TSV` / `Translate` / `Use Cloud` / `LaTeX`）。
- **R6. 纯 Rust 原生自适应数学公式转 LaTeX 预览窗**：
  - 支持多模态 Vision LLM（复用 OpenAI-compatible HTTP / 密钥基础设施与 Cloudflare Workers AI 网关 `image_url` 透传），客户端执行 `preprocess_formula_image`（深色反色、`Lanczos3` 清晰缩放 `<= 1600px` 与对称白边），服务端/网关强化等式左侧保留防幻觉提示词与思考模型配额，并在未配置或失败时优雅降级到本地 OCR + 启发式公式格式化；支持 `Stacked / Split` 自适应对照（`min-width: 700px`）、CF 网关一键切换 `gemma4 | qwen | mistral | deep` 并展示实际/重路由/降级模型徽章。
  - 使用 `clippy-capture` 内置 `resvg` + `tiny-skia` + 跨平台数学/CJK 字体融合方案与每窗共享 `LatexPreviewFontDb` 实现 100% 离线 LaTeX AST（含 `MAX_AST_DEPTH = 64` 防护、`\mathbf`/`\mathbb`/`\mathcal`/`\text` 字体上下文保留上下标、顶层/环境 `&`/`\\` 对齐与 `\begin{array}`/`cases`/`Vmatrix`）→ SVG → 光栅高清预览图，支持 `120 ms` 防抖编辑、实时 `inspect_latex_syntax` 语法状态胶囊、`Reset`、`Raw` / `$...$` / `$$...$$` / `\[...\]` 四种定界包装、`ScrollView` 逻辑像素 `75%..=160%` 缩放平移、复制 PNG 与直接贴图。

## Decisions (ADR-lite)
- **Context**: Capture 当前走独立 `CaptureTool`/`MarkVisual`，而 Pin/Viewer 走 `EditableCanvas` + `render_v2`。
  **Decision**: 本阶段（Phase 1）统一三端 UI 交互并将 `Text.capsule` / `Spotlight` / `Watermark` 等高频能力无缝接入双方（后端继续兼容保留历史 `Annotation::Step` 渲染，UI 工具栏已精简移除序号工具），`Blur / Measure / Magnifier` 在 Pin & Viewer 完整提供并在 Capture 后续并入 `EditableCanvas`；公式预览采用纯 Rust AST→SVG→`resvg`，不引入 WebView 与外部 npm/CDN。
  **Consequences**: 保持零新增外部 Cargo 依赖（`--locked` 离线可编），安装包零膨胀，Wayland 与 Windows/macOS 全平台表现一致。

## Acceptance Criteria
- [x] `cargo test --locked`（含圆角拟合与去色边、纯像素吸附、隐私打码、LaTeX 光栅化、表格 TSV/多行多列布局、排序严格全序、空白格补识、Pin 布局与拆离式编辑定位单测）全部通过（Linux 宿主全量 0 失败）。
- [x] Capture 默认单行 + 展开子栏 + `Smart redact` + 融合样式选项浮窗（含连续粗细滑条、默认空水印与自动窗口圆角）在无头 X11 回归中实测像素生效且视觉无遮挡重叠。
- [x] Pin 闲置无右竖条、1:1 原位弹出、`PinEditBarWindow` / `PinAdjustmentsWindow` 拆离编辑（切入/退出主窗 0 撑宽 0 位移）、等比放大与重置、`⋯` 菜单、Viewer `UnifiedAnnotationBar`、`ImageTextWindow` 分栏与 `FormulaWindow` 双栏预览经 `scripts/test-slint-x11.sh` 实图截图验证通过。
- [x] `TMPDIR=/tmp ./scripts/ci-local.sh`（默认 `current` 全套门禁 24/24 项）与 `./scripts/check-gnome-extension.sh` 全部 PASS（0 fail, 0 skip；Windows/macOS 待同 SHA 远程 CI）。

## Out of Scope
- 不在无法使用系统/扩展窗口定位坐标的纯非 GNOME Wayland 会话（如无定位扩展的 wlroots / KWin）强制开启独立 OS 浮窗，这类会话统一保留 `PinnedWindow` 窗内 `84px` / `edit-dock-overlay` 浮动兜底。
- 不在本轮引入跨平台原生 `Ctrl/Shift` 拖出 OS 临时 PNG 文件的 XDND/`DoDragDrop`/`NSDraggingSession` 桥接（留作 `clippy-platform` 后续专项 `A2.2`）。
- 不新增独立 ONNX 公式深度学习权重下载器（本地识别沿用 PP-OCRv6 + 公式启发式，高精度公式复用现有 OpenAI-compatible 视觉模型接口）。
