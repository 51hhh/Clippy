# Clippy Slint 组件库

新页面从 [components.slint](components.slint) 导入共用组件。颜色和几何尺寸在 [theme.slint](theme.slint) 维护，普通窗口可继承 [ClippyWindow](window.slint)。组件沿用六种 Clippy 主题，原生输入框、复选框和下拉框使用同一主题的明暗模式。

| 组件 | 使用场景 |
| --- | --- |
| `WindowHeader` / `LibraryHeader` | 标准应用窗口 / 带标题和简介的工作区、录屏库 |
| `SurfaceButton` | 普通、描边、主操作、危险操作、胶囊式选择和纯图标按钮 |
| `IconToolButton` | 继承 `SurfaceButton` 的纯图标工具按钮（支持选中、焦点环与自适应图标着色） |
| `ColorSwatch` | 带外圈选中态与键盘焦点环的颜色选择圆点 |
| `FormButton` | 可滚动表单内的操作按钮，交互高度至少 32 px |
| `SurfaceToggle` / `ToggleRow` | 用主题强调色呈现的开关，以及带主文案/副说明的整行开关控件 |
| `PageTabs` | 传入页签文案和选中索引，通过 `select(index)` 处理切页 |
| `SurfaceCard` / `SectionCard` / `StatusBadge` | 资料卡片、带标题与可选强调竖条的自适应分区卡片及状态标签 |
| `ConfirmBar` | 内联危险操作二次确认条（支持横向与窄栏纵向堆叠） |
| `EmptyState` | 列表空状态，也可传入加载中的文案 |
| `ClippyIcon` / `Keycap` | 线性图标、键盘快捷键提示 |
| `LanguageNames` | 统一把语言代码（如 `en`、`zh-Hans`、`ja`）映射为本地化语言名 |
| `CanvasIcons` / `CanvasColorPalette` / `EditableCanvas` / `UnifiedAnnotationBar` / `CanvasAdjustmentsPopover` | [canvas-tools.slint](canvas-tools.slint) 提供的 18 工具双行收敛图标条、连续线宽滑条、6 色调色板、原位点击文字画布预览/选区框及含圆角/水印的 6 项轻量调节浮窗 |
| `FormulaWindow` / `ImageTextWindow` | [formula.slint](formula.slint) 自适应公式转 LaTeX 对照窗与 [vision.slint](vision.slint) 三分页 OCR / QR / 表格识字窗 |

## 页面接入

- 背景用 `ClippyTheme.background`，浮层和卡片用 `elevated`，鼠标悬停用 `hover`。强调色用 `highlight` 或 `accent`，文字按 `foreground`、`muted`、`subtle` 区分层级。
- 纯图标按钮用 `label` 提供可读的动作名，把 `caption` 留空。可见文案统一使用 `@tr`，中文词条维护在 [clippy-slint.po](../i18n/zh-CN/LC_MESSAGES/clippy-slint.po)。
- 每组主要操作使用 `primary`，例如保存设置或翻译。并列次要操作可用 `outlined`，删除确认可组合 `outlined` 和 `danger`。
- 在纵向布局内让 `EmptyState` 占满剩余高度，或者像工作区网格一样显式给它内容区的宽高。组件会在该区域居中，并根据空间换行。
- 窗口拖动从 `ClippyTheme` 的对应标题栏函数判断命中区域。内容、筛选、选中状态以及异步操作由业务窗口负责。

可从[设置](settings.slint)、[历史列表](history.slint)、[历史侧栏](history-preview.slint)、[工具箱](tools.slint)、[动作面板](launcher.slint)、[编辑器](editor.slint)、[查看器](viewer.slint)、[贴图](pins.slint)、[识字](vision.slint)、[公式](formula.slint)、[贴图工作区](workspace-grid.slint)和[录屏库](recording.slint)查看接入。新页面至少检查窄窗口和明暗主题，涉及可点击控件时也检查键盘操作。 [需求 SLINT-UI-COMPONENTS-01](../../../docs/superpowers/specs/2026-12-01-slint-ui-components.md) · [需求 SLINT-CANVAS-TOOLS-01](../../../docs/superpowers/specs/2026-12-01-slint-canvas-tools.md) · [需求 v2.1 重构](../../../docs/superpowers/specs/2026-12-15-capture-pin-vision-redesign.md)
