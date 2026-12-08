# Clippy 标准回归缺陷目录（Regression Catalog）

> 本文档将日常研发与真实使用中反复暴露的缺陷沉淀为标准编号（`REG-01` ~ `REG-06`），每类缺陷均绑定明确的不变量（Invariant）、黄金测试语料及纯代码层自动化测试入口，防止同一类问题在不同分支或不同子系统中回潮。

---

## 缺陷分类总览

| 编号 | 缺陷域 | 标准问题描述 | 核心不变量（Invariant） | 纯代码层自动化防护 |
|---|---|---|---|---|
| `REG-01` | **Slint 布局溢出与截断** | 无空格长串（长 URL、JWT、Base64）撑破 400px 侧栏或编解码/工具字段卡片并裁切右边框/`Copy` 按钮；译文区被硬限高（如 `110px`）截断；各端双引擎按钮不统一 | ① 容器内 `StyledText` 声明 `min-width: 0px; preferred-width: 0px;` 与锁定 `content-width`；② `kv-card`/`color-card`/`CodecWindow`/`ToolsWindow` 值使用 `wrap: char-wrap`；③ 译文区不加矮限高；④ 侧栏、文字工具与 OCR 窗均直连 `Translate` + `Online` 回调 | [check-slint-ui-contracts.test.mjs](../scripts/check-slint-ui-contracts.test.mjs) |
| `REG-02` | **窗口状态机与跨平台能力** | 失焦隐藏条件、多屏混合 DPI/透明合成与权限状态在不同端/版本间漂移 | 面板焦点状态机确定且可测；跨平台分发统一经由 `Capabilities`；不因平台差异破坏核心历史/预览流转 | `clippy-platform` / `clippy-slint` 核心状态机单元测试 |
| `REG-03` | **富文档分类与解析安全** | Python/Shell/YAML `#` 注释误判为 Markdown；引用后接列表漏 flush；空链接/图 alt 异常；十进制数误判 Hex；ASCII 横幅误判表；HTML 外壳代码漏高亮；非预期可点链接 | ① 所有分类器对脏文本具备负向护栏；② 剪贴板预览外链/外部资源保持惰性，可点击链接严格校验证书/HTTPS；③ 超深嵌套与超大表安全回退 | [preview-edge-cases.json](../tests/fixtures/preview-edge-cases.json) + [preview_document.rs](../apps/slint/src/app/preview_document.rs) |
| `REG-04` | **OCR 版面聚类与选框状态** | 单框碎片过多未分段/建表；轻微 `px` 抖动破坏同行合并；双栏散文误判成表格；`Ctrl+点击` 顺序被空间排序覆盖；配置变更后未同步侧栏状态 | 容错按中位行高自适应；`Ctrl+点击` 严格保点击序；配置同步实时更新可云端重译标记 | [layout_rules.rs](../crates/clippy-vision/src/layout_rules.rs) + [vision.rs](../apps/slint/src/app/vision.rs) |
| `REG-05` | **混排语种识别、离线 NMT 保真与网关一致性** | 中英混排技术笔记（含路径/下划线/CamelCase/缩写）被误判为英文；离线引擎跳过拉丁语词识别导致欧语未回退云端；Argos CTranslate2 整行吞段/毁坏 `•` 与 `{}`；Rust 端与 Cloudflare Worker 语种/提示词漂移 | ① **Rust 端与 CF Worker 语种识别、方向决策与在线提示词对共享语料输出 100% 一致**；② `local_offline` 复用 `detect_text_language`；③ `segment_line` 无损切分且在 `zh-en` 与 `(` 间保留规范空格；④ `CloudRetranslateMemory` 与各窗 `Online` 按钮统一 | [translate-direction-corpus.json](../tests/fixtures/translate-direction-corpus.json) + [direction.rs](../crates/clippy-translate/src/direction.rs) + [local_offline.rs](../crates/clippy-translate/src/providers/local_offline.rs) + [worker.test.mjs](../workers/cf-translate/test/worker.test.mjs) + [main.rs](../apps/translate-worker/src/main.rs) + [preview.rs](../apps/slint/src/app/preview.rs) + [check-slint-ui-contracts.test.mjs](../scripts/check-slint-ui-contracts.test.mjs) |
| `REG-06` | **i18n 完整性与 CI 门禁对齐** | `.po` 存在重复 `msgid` 或新增 `@tr(...)` 漏翻/占位符错配；子项目单测或 UI 契约未接入默认 CI 导致漏跑 | ① `clippy-slint.po` 0 重复 `msgid`、所有 UI `@tr(...)` 100% 非空翻译且占位符 `{n}` 一致；② 本地 `ci-local.sh` 与 `.github/workflows/build.yml` 同步覆盖全部纯代码检查 | [check-slint-ui-contracts.test.mjs](../scripts/check-slint-ui-contracts.test.mjs) + [ci-local.sh](../scripts/ci-local.sh) + [build.yml](../.github/workflows/build.yml) |

---

## 新增回归条目的标准流程

每次修复一个**用户可复现 Bug** 时，除完成代码修复外，须在同一个分支内完成以下 3 步：

1. **归类或追加编号**：优先归入现有 `REG-01` ~ `REG-06`（确属全新大类时顺序追加 `REG-07`）。
2. **补充最小纯代码回归用例**：把脱敏后的真实触发输入加入共享语料（`tests/fixtures/`）或对应模块单元测试 / 静态契约检查中，先确认修复前可失败、修复后稳定通过（零桌面/GUI 依赖，耗时控制在秒级）。
3. **验证门禁闭环**：运行 `TMPDIR=/tmp ./scripts/ci-local.sh` 确认全量 0 失败、0 跳过，并在 PR / `CHANGELOG.md` 写明覆盖与未实测边界。
