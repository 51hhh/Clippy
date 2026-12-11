# `LS-PASSTHROUGH-01` — 桌面控制权归还与被动实时流式长截图重构

## Goal

重构 Clippy v2.0 长截图交互与拼接引擎：用户在选区界面点击长截图后，立即关闭冻结遮罩、把桌面控制权完整归还给底层应用，用户直接通过滚轮、触控板、拖动滚动条或键盘自由滑动即可在后台实时流式拼接长图，彻底废除独立阻挡弹窗（`400×560` `LongshotWindow`）和 Wayland 默认强制指针授权弹窗。

## 业界与开源参考调研结论

| 参考项目 | 交互与窗口架构 | 采帧与拼接核心机制 | 对 Clippy 的设计约束 |
|---|---|---|---|
| **PixPin**（[pixpin-analysis.md](../../pixpin-analysis.md)） | 选区后归还桌面焦点；选区外侧高亮框 + 选区外紧凑工具条 + 侧边实时拉长预览窗，直接支持鼠标滚轮/触控板/滚动条手动滑 | ~100ms 周期采集固定 ROI；横向缩至宽 `≤512` 保留滚动轴全高；差分外接框 `<30%` 判静止（忽略闪烁光标）；分层剪枝匹配；半帧覆盖接入 | ① 归还桌面 + 被动持续采帧 + 侧边实时预览；② 差分初筛过滤局部微动；③ 中点接缝消除顶/底栏重影；④ 保留 Clippy 原子事务提交语义 |
| **Snow Shot**（`mg-chao/snow-shot`） | 透明穿透选区框 + 选区外浮条 + 侧边预览 | Rust 后端负责特征/行重叠匹配与内存管理，失配不杀会话 | 保持重计算与大栅格内存治理在 `clippy-capture`，滑脱可回滚自愈 |
| **wayscrollshot**（`jswysnemc/wayscrollshot`） | Wayland 下多纵向带签名匹配 | 将宽度划分 **8 条纵向采样带**，动态降权/排除静态侧栏、留白和滚动条，并抑制重复纹理 | 引入 8-Band 动态权重与 NMS 排除半径，提升复杂桌面/网页抗干扰能力 |
| **Shottr / CleanShot X** | 手动滚动为主路径，自动滚动降级为可选辅助 | 识别连续静止边缘，接缝避开固定顶/底栏；停顿观察补刷懒加载内容 | 双条件静态边缘识别 + Stage 3.5 停稳原地懒加载刷新 |
| **`winit` / 平台窗口实测** | `with_active(false)` 仅对 Windows/macOS 生效；每个 Slint 窗口带独立 GPU/Skia 上下文 | X11 无合成器时透明窗易黑底；Win 分层窗 + `WDA_EXCLUDEFROMCAPTURE` + `CS_DROPSHADOW` 会出黑框 | ① **选区外侧边框彻底去 Slint 化**（X11 `x11rb override_redirect` / Win 无阴影 Win32 层 / GNOME 扩展 `St.Widget`）；② X11 浮条加 `_NET_WM_WINDOW_TYPE_UTILITY` + `_NET_WM_USER_TIME = 0`；③ 侧边预览使用 O(1) 固定视口缓冲区 |

## ADR-lite 架构决策

### Decision 1：全面采用桌面穿透 + 被动实时流式拼接（移除自动滚动）
- **Context**：既有 `LongshotWindow` 弹出独立 `400×560` 对话框，迫使用户切换窗口手动点击加帧或交出鼠标自动滚动，并在 Wayland 下强依赖 `RemoteDesktop` 权限弹窗；真实桌面上手动滑屏已完全足够，注入式自动滚动只会增加多平台权限弹窗、窗口抢焦与状态同步复杂度。
- **Decision**：废除 `LongshotWindow` 并从 v2.0 Slint 实现中彻底移除自动滚动代码（删除 `clippy_platform::scroll`、`wayland_scroll`、`longshot::automatic` 及 HUD/托盘自动滚动入口），选区进入长截图后立即释放冻结遮罩与焦点，开启后台常驻 `RegionReader` 实时监听用户物理滚动。
- **Consequences**：四平台零额外滚动权限弹窗即可长截图；用户可持续使用任意原生滚动手势；代码职责与状态机显著收敛。

### Decision 2：跨平台 UI 防入镜与零 Slint 原生边框
- **Context**：Slint 窗口会创建独立图形上下文与 swapchain，不宜为 4 条细边框启动 4 个 Slint 窗口；且各系统对置顶、非激活、采集排除的支持差异显著。
- **Decision**：
  1. **原生极轻选区外框（零 Slint）**：X11 使用 `x11rb` 4 条 `override_redirect(1)` 2px 外置纯色细条窗；Windows 使用纯 Win32 无阴影 `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST` + 映射后设置 `WDA_EXCLUDEFROMCAPTURE`；GNOME Wayland 经 Shell 扩展 v8 在 `Main.uiGroup` 绘制非交互 `St.Widget` 外侧细框；macOS 与无扩展 Wayland 首期安全省略边框（不强行弹窗遮挡）。
  2. **Slint HUD 与 O(1) 侧边预览窗（≤2 个窗口）**：经泛化后的 `recording_control` 几何规划（含 48px 三档贴边回退）摆放到选区外安全区，结合 `host.rs` `NonActivating` 挂钩、Windows `WDA_EXCLUDEFROMCAPTURE` / macOS `SCContentFilter` 多窗排除、X11 `WindowEvent::Moved` 拖入守卫与 GNOME 扩展 `PlaceWindow` 重试置顶保证不入镜；全屏无安全空间或无自定位能力 Wayland 环境直接零浮窗，改用系统托盘 + 再按截图快捷键收尾。
- **Consequences**：严格守住“不遮挡选区、不进入成图像素、不抢占焦点、低显存开销”四条红线。

### Decision 3：四阶段 + 2D 全向流式拼接引擎与邻域中点接缝防重影
- **Context**：连续物理滚动不满足 70ms 字节级静帧等待；旧 `overlap.rs` 每帧分配 2× 全尺寸 `rotate90` RGBA 及 8× `GrayFrame`，旧 `canvas.rs` 早帧覆写晚帧导致固定底栏重复盖章、在 `AxisState::Multi` 转向或跨原点回滚后接缝失效并关闭历史条带压缩，且 1D 正交估计与竖向-only 侧边预览无法胜任随意上下左右及 2D 自由拼接。
- **Decision**：
  1. 后台 `LongshotStreamTracker` 按四阶段+全向恢复流水线运行：**Stage 1 极速差分初筛 → Stage 2 缓存灰度平面 `LumaPlane` 与新配准引擎 [`registration.rs`](crates/clippy-capture/src/longshot/registration.rs)（阶段 A 帧差掩码紧凑 `DiffRoi` 与活跃行列提取、隔离闪烁噪点及前缀自周期检定 → 阶段 B1 基于 O(N log N) 1D FFT + 前缀和的正交方向梯度投影 `|∂I/∂x|`/`|∂I/∂y|` 窗口化 ZNCC 峰值提案 → 阶段 B2 盒式梯度 + Hann 窗 2D 相位相关全向初搜 → 阶段 C 仅针对 `D(p) || D(q)` 有效变化像素的掩码分桶截尾验证与 `±4px` 副轴微漂精修，消除纯色背景零误差注水、固定左侧栏污染与 `dy=0` 对横向滚动的黑洞吞帧）→ Stage 3 封顶 `commit_min <= 120` 停稳尾帧补齐（及结束时 `flush_pending` 立即落盘，且仅在相对已提交锚点确无 net 位移时清理 `pending_tail`）→ Stage 3.5 受回访与纵横双轴静止比例（行 ≥ 35% 且列 ≥ 15%）双重保护的停稳原地懒加载刷新**；失配切为 `TrackingLost` 保留锚点池（含原点 `(0, 0)` 等最多 6 个锚点），支持精确回停零位移恢复与原点/检查点快跳自愈。
  2. 合成采用**邻域感知多片区中点接缝**（Phase A 对齐邻帧接缝 + Phase B 同带受边距保护的交叉扣除，突破 `AxisState::Multi` 与 `frames.last()` 限制），并由纵（顶/底）、横（左/右）独立双轴 `AxisEdgeDetector` 检测固定栏与右侧滚动条安全边距，同时消除跨方向、转角、回环与跨原点回滚时的固定栏重影与空洞。
  3. 保留近期 `UNDO_KEEP_FULL_FRAMES = 4` 帧完整像素并在无撤销依赖引用时统一压缩更早期历史帧可见边界（单轴与多轴均不撞上 `256 MiB` 上限）；`undo()` 完整恢复被裁剪邻接帧 `visible_pieces`；侧边预览 `preview_viewport_pixels` 基于当前活跃二维视口坐标 `(viewport_x, viewport_y)` 生成恒定有界预览，彻底脱离全图 `materialize()`。
- **Consequences**：支持任意上下左右切换、反向越过原点续拼、二维回环及斜向微漂/平移；单帧追踪降耗、抗常见网页/聊天长尾干扰、突破 `256 MiB` 提前触顶问题，并确保 100% 向后兼容 `clippy-capture` 公共接口（不影响 `apps/legacy-tauri`）。

## Requirements

- **R1 · 桌面控制权归还与入口衔接**：选区进入长截图后立即销毁遮罩并归还焦点；外侧框与 HUD 不抢夺底层输入焦点且选区内部 100% 穿透；已有查看器打开时不静默吞掉长截图任务。
- **R2 · 跨平台防入镜与原生边框**：辅助框/HUD/侧边预览严禁落入采集帧与成图像素；Windows 10 2004+ 启用 `WDA_EXCLUDEFROMCAPTURE`（无原生阴影）、macOS 支持多 `MacControlWindow` 排除、X11 `GeometryOnly` 严格外置 + `x11rb` 4 条 `override_redirect` 细框、GNOME 扩展 v8 绘制外侧框；无安全空间自动零遮挡降级，支持托盘及再按截图全局快捷键直接完成。
- **R3 · 实时被动流式拼接引擎**：支持事件型（`FrameDemand::New` 零空闲轮询）与轮询型（X11 快速块解码 + 动静自适应变频 `40ms / 110ms`）`RegionReader` 采集流；完整实现 Stage 1/2/3/3.5 流水线与 `TrackingLost` 回滚自愈。
- **R4 · 算法鲁棒性与性能内存预算**：基于缓存 `LumaPlane` 执行紧凑 `DiffRoi` + 1D 方向梯度投影 ZNCC + 2D 高通相位相关 + `D(p) || D(q)` 有效变化像素掩码精排（消除双 `rotate90` 与高留白/固定边栏失真）、NMS 排除半径 `>3`、纵/横静止列比例双护栏、双条件固定边缘检测 + 中点接缝合成、落后历史帧单轴条带压缩、O(1) 无 `materialize()` 增量滑动视口预览，并移除废弃的 `VerticalStitcher` 测试遗留。
- **R5 · 极简悬浮条交互与导出闭环**：紧凑 `400×48` HUD 提供预览折叠、撤销（带画面未变防重拼）、复制、保存 PNG、贴图、完成（进查看器）与取消；彻底移除自动滚轮注入模块与相关按钮；全量文案走 `tr()` 并更新 `zh-CN` 词库。

## Acceptance Criteria

- [x] `clippy-capture` 单测覆盖（53 项长截图单测）：
  - [x] 行唯一编码变速滚动（含小步微动 + 停稳尾帧 + 结束立即 `flush_pending`）输出行号严格连续、无漏行、无重复行；
  - [x] 选区内闪烁光标 / 局部动态区域静止期不误触发拼接；
  - [x] 固定顶栏 + 固定底栏 + 固定左侧边栏/右侧滚动条同在时，多轴转向及越过原点回滚下成图正文零重影；
  - [x] 20% 固定左侧栏 + 右侧滚动条下纵向位移估计准确；
  - [x] 1D 方向梯度投影 ZNCC + `DiffRoi` 在 IDE/终端（21.6% 固定左栏 + 45% 右侧留白 + 细字行抗锯齿）、宽数据表（固定表头首列 + 100px 周期列网格）、仅占 18% 高度局部 `<pre>` 横滑及极高留白（平均梯度 `< 4/255`）带微竖漂斜滑等真实桌面 UI 横滚场景准确对齐；
  - [x] 先纵滚停顿再连续小步横滚（`60px` 触发封顶 `commit_min=120` 即时提交）及回滚停稳不被 `try_lazy_refresh` 或 `dy=0` 误吞；
  - [x] 抗锯齿轻模糊样本下 NMS 不误报 `LongshotEstimateAmbiguous`，且对称快轴不漏检 90° 转向；
  - [x] 2D 相位相关全向平移与 `±4px` 副轴漂移估计准确，2D 回环接缝零透明空洞；
  - [x] 快滑跳屏触发 `TrackingLost` 后精确回停零位移、原地甩回原点或微回滚均自动恢复续拼，成品完整连续；
  - [x] 停稳后局部骨架屏变高清图（Stage 3.5）原地更新最新关键帧像素，且回访期间绝不误覆写末帧；
  - [x] `1920×1080` 选区单轴及多轴转向后内存条带压缩不触发 `256 MiB` 上限，且多步 `undo()` 像素级无损；
  - [x] `preview_viewport_pixels` 在不调用全图 `materialize()` 下按活跃二维视口坐标返回可读横向/2D/纵向有界视口图像。
- [x] `clippy-platform` 单测覆盖：X11 32-bpp 快速像素解码与 `PixelLayout::decode` 逐字节等价；`plan_side_preview` 零重叠规划；GNOME 扩展协议 v8 契约测试。
- [x] `apps/slint` 与 UI 契约检查：`node --test scripts/check-slint-ui-contracts.test.mjs` 全部通过，`zh-CN` 无遗漏未译条目与占位符不匹配。
- [x] Linux 本地完整门禁：`TMPDIR=/tmp ./scripts/ci-local.sh` 全绿，包含 Xvfb 下 `slint-x11.py` 与更新后的 `slint-longshot-x11.py`（全四方向 + 同一会话任意下/右/上/左 2D 手动滚轮穿透长截图 + 顶底栏零重影 + 滑脱回滚自愈）。
- [x] 文档更新：`docs/architecture.md` 与 `CHANGELOG.md` `## 未发布` 同步更新，并严格写明未运行的 Windows/macOS 原生 CI 与真机桌面边界。

## Out of Scope

- 不引入神经网络/光流视角形变矫正拼接；
- 不实现反向滚动自动裁切成品头尾（仅做回访去重与回滚续接，裁剪交由查看器/编辑器）；
- 不在无 `wlr-layer-shell` 的普通 Wayland 绕过合成器限制做假置顶，不引入 `libgtk-layer-shell` 编译期硬依赖；
- 不在长截图进行时内置实时画笔标注；
- 不实现超过 `65,536px` 的超长分块流式 JPEG 编码；
- 不实现 macOS 原生外框颜色 API 改造（避免新增未验证 `objc2-app-kit` feature 影响 `--locked` 构建）。

## Milestones

- **M1 · 流式拼接核心 + 平台采帧与原生边框基础（`clippy-capture` + `clippy-platform`）**
- **M2 · 桌面穿透 HUD 宿主、O(1) 预览窗与常驻流 Worker（`apps/slint`）**
- **M3 · GNOME 扩展 v8 外侧框、X11 QA 穿透回归与文档/CHANGELOG 收口**
