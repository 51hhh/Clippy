import { strict as assert } from "node:assert";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function readRepoFile(relPath) {
  return readFileSync(path.join(REPO_ROOT, relPath), "utf8").replace(/\r\n/g, "\n");
}

function unescapeQuoted(raw) {
  return raw
    .replace(/\\n/g, "\n")
    .replace(/\\t/g, "\t")
    .replace(/\\"/g, '"')
    .replace(/\\\\/g, "\\");
}

function extractBalancedBlock(source, marker) {
  const start = source.indexOf(marker);
  assert.ok(start >= 0, `Missing expected Slint section: ${marker}`);
  const openBrace = source.indexOf("{", start);
  assert.ok(openBrace >= 0, `Missing '{' for Slint section: ${marker}`);
  let depth = 0;
  for (let i = openBrace; i < source.length; i += 1) {
    const ch = source[i];
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) {
        return source.slice(openBrace + 1, i);
      }
    }
  }
  assert.fail(`Unclosed block for Slint section: ${marker}`);
}

function parsePoEntries(poSource) {
  const entries = [];
  let mode = null;
  let current = null;

  const flush = () => {
    if (current !== null) {
      entries.push(current);
      current = null;
    }
    mode = null;
  };

  for (const rawLine of poSource.split("\n")) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) {
      if (!line) flush();
      continue;
    }
    if (line.startsWith("msgid ")) {
      flush();
      const m = line.match(/^msgid\s+"((?:[^"\\]|\\.)*)"$/);
      assert.ok(m, `Invalid msgid line: ${line}`);
      current = { id: unescapeQuoted(m[1]), str: "" };
      mode = "id";
      continue;
    }
    if (line.startsWith("msgstr ")) {
      assert.ok(current !== null, `msgstr without preceding msgid: ${line}`);
      const m = line.match(/^msgstr\s+"((?:[^"\\]|\\.)*)"$/);
      assert.ok(m, `Invalid msgstr line: ${line}`);
      current.str = unescapeQuoted(m[1]);
      mode = "str";
      continue;
    }
    const cont = line.match(/^"((?:[^"\\]|\\.)*)"$/);
    if (cont && current !== null && mode) {
      const piece = unescapeQuoted(cont[1]);
      if (mode === "id") current.id += piece;
      else current.str += piece;
      continue;
    }
    // Ignore msgctxt / plural lines if added later, cleanly ending current simple entry if needed
    if (line.startsWith("msgid_plural ") || line.startsWith("msgstr[")) {
      mode = null;
    }
  }
  flush();
  return entries;
}

test("REG-01: rich-document.slint enforces anti-overflow constraints on StyledText and cards", () => {
  const richDoc = readRepoFile("apps/slint/ui/rich-document.slint");

  const docText = extractBalancedBlock(richDoc, "component DocumentText inherits StyledText");
  assert.match(docText, /\bmin-width:\s*0px;/);
  assert.match(docText, /\bpreferred-width:\s*0px;/);

  const docView = extractBalancedBlock(richDoc, "export component RichDocumentView inherits ScrollView");
  assert.match(docView, /\bhorizontal-scrollbar-policy:\s*always-off;/);
  assert.match(docView, /\bcontent-width:\s*root\.visible-width;/);

  const docTable = extractBalancedBlock(richDoc, "component DocumentTable inherits ScrollView");
  assert.match(docTable, /\bhorizontal-scrollbar-policy:\s*as-needed;/);

  const kvCard = extractBalancedBlock(richDoc, "if block.kind == RichBlockKind.kv-card: Rectangle");
  assert.match(kvCard, /text:\s*block\.raw-text;[\s\S]*?\bwrap:\s*char-wrap;/);
  assert.match(kvCard, /text:\s*kv\.value;[\s\S]*?\bwrap:\s*char-wrap;/);
  assert.doesNotMatch(kvCard, /text:\s*(?:kv\.value|block\.raw-text);[\s\S]{0,260}\bwrap:\s*word-wrap;/);

  const colorCard = extractBalancedBlock(richDoc, "if block.kind == RichBlockKind.color-card: Rectangle");
  assert.match(colorCard, /text:\s*kv\.value;[\s\S]*?\bwrap:\s*char-wrap;/);
  assert.doesNotMatch(colorCard, /text:\s*kv\.value;[\s\S]{0,260}\bwrap:\s*word-wrap;/);
});

test("REG-01 & REG-05: history-preview.slint renders complete translations and exposes Local + Online buttons", () => {
  const preview = readRepoFile("apps/slint/ui/history-preview.slint");

  assert.match(preview, /img-scroll\s*:=\s*ScrollView[\s\S]{0,160}\bcontent-width:\s*img-scroll\.visible-width;/);
  assert.match(preview, /text-scroll\s*:=\s*ScrollView[\s\S]{0,160}\bcontent-width:\s*text-scroll\.visible-width;/);

  // Every StyledText inside the sidebar must keep zero minimum/preferred width to avoid stretching past 400px
  let offset = 0;
  let styledCount = 0;
  while (true) {
    const idx = preview.indexOf("StyledText {", offset);
    if (idx < 0) break;
    const block = extractBalancedBlock(preview.slice(idx), "StyledText");
    assert.match(block, /\bmin-width:\s*0px;/, `StyledText at offset ${idx} missing min-width: 0px`);
    assert.match(block, /\bpreferred-width:\s*0px;/, `StyledText at offset ${idx} missing preferred-width: 0px`);
    styledCount += 1;
    offset = idx + "StyledText {".length;
  }
  assert.ok(styledCount >= 3, `Expected at least 3 StyledText blocks in history-preview.slint, found ${styledCount}`);

  // No hard 110px clamp cutting off multi-line translations
  assert.doesNotMatch(preview, /height:\s*min\(\s*110px\s*,/);

  // Both Image OCR and Text sidebar preview expose Local + Online translation triggers
  const localCalls = preview.match(/root\.translate\(/g) ?? [];
  const cloudCalls = preview.match(/root\.translate-cloud\(/g) ?? [];
  assert.ok(localCalls.length >= 2, "Expected root.translate(...) in both image and text previews");
  assert.ok(cloudCalls.length >= 2, "Expected root.translate-cloud(...) in both image and text previews");
  assert.match(preview, /if root\.cloud-translation-available:/);
});

test("REG-01 & REG-05: codec, tools, and vision windows keep anti-overflow guards and dual translation wiring", () => {
  const codec = readRepoFile("apps/slint/ui/codec.slint");
  const codecFieldsScroll = extractBalancedBlock(codec, "fields-scroll := ScrollView");
  assert.match(codecFieldsScroll, /\bcontent-width:\s*fields-scroll\.visible-width;/);
  assert.match(codecFieldsScroll, /text:\s*field\.value;[\s\S]*?\bwrap:\s*char-wrap;/);

  const codecResultScroll = extractBalancedBlock(codec, "result-scroll := ScrollView");
  assert.match(codecResultScroll, /\bcontent-width:\s*result-scroll\.visible-width;/);
  const codecStyled = extractBalancedBlock(codecResultScroll, "StyledText");
  assert.match(codecStyled, /\bmin-width:\s*0px;/);
  assert.match(codecStyled, /\bpreferred-width:\s*0px;/);

  const tools = readRepoFile("apps/slint/ui/tools.slint");
  const toolsFieldsScroll = extractBalancedBlock(tools, "fields-scroll := ScrollView");
  assert.match(toolsFieldsScroll, /\bcontent-width:\s*fields-scroll\.visible-width;/);
  assert.match(toolsFieldsScroll, /text:\s*field\.value;[\s\S]*?\bwrap:\s*char-wrap;/);
  assert.match(tools, /cloud-translation-available/);
  assert.match(tools, /root\.translate-cloud\(/);

  const vision = readRepoFile("apps/slint/ui/vision.slint");
  assert.match(vision, /cloud-translation-available/);
  assert.match(vision, /root\.translate-cloud\(/);
});

test("REG-05: OpenAI-compatible Rust prompt and Cloudflare Worker prompt share identical technical-token preservation rules", () => {
  const rustPrompt = readRepoFile("crates/clippy-translate/src/providers/openai_compatible.rs");
  const cfModels = readRepoFile("workers/cf-translate/src/models.js");
  const expectedPhrase =
    "code identifiers (snake_case, CamelCase, brace globs, symbol/issue references), inline code";
  assert.ok(rustPrompt.includes(expectedPhrase), "openai_compatible.rs missing unified code-identifier Rule 3");
  assert.ok(cfModels.includes(expectedPhrase), "workers/cf-translate/src/models.js missing unified code-identifier Rule 3");
});

function listRustFiles(dir) {
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) files.push(...listRustFiles(full));
    else if (entry.name.endsWith(".rs")) files.push(full);
  }
  return files.sort();
}

test("REG-06: zh-CN .po translation catalog has zero duplicate msgids, complete @tr and Rust tr/message coverage, and matching placeholders", () => {
  const poSource = readRepoFile("apps/slint/i18n/zh-CN/LC_MESSAGES/clippy-slint.po");
  const entries = parsePoEntries(poSource);

  const poMap = new Map();
  const duplicates = [];
  for (const entry of entries) {
    if (!entry.id) continue;
    if (poMap.has(entry.id)) {
      duplicates.push(entry.id);
    }
    poMap.set(entry.id, entry.str);
  }
  assert.deepEqual(duplicates, [], `Duplicate msgids in clippy-slint.po: ${duplicates.join(", ")}`);

  const uiDir = path.join(REPO_ROOT, "apps/slint/ui");
  const slintFiles = readdirSync(uiDir).filter((name) => name.endsWith(".slint")).sort();
  const missingTr = [];
  for (const file of slintFiles) {
    const content = readFileSync(path.join(uiDir, file), "utf8").replace(/\r\n/g, "\n");
    for (const match of content.matchAll(/@tr\(\s*"((?:[^"\\]|\\.)*)"/g)) {
      const key = unescapeQuoted(match[1]);
      const translated = poMap.get(key);
      if (!translated || !translated.trim()) {
        missingTr.push(`${file}: ${JSON.stringify(key)}`);
      }
    }
  }
  assert.deepEqual(missingTr, [], `Missing/untranslated @tr strings in clippy-slint.po:\n${missingTr.join("\n")}`);

  const srcDir = path.join(REPO_ROOT, "apps/slint/src");
  const missingRustTr = [];
  const rustTrPattern = /\b(?:tr|message)\(\s*(?:r(#*)"([\s\S]*?)"\1|"((?:[^"\\]|\\.)*)")/g;
  for (const file of listRustFiles(srcDir)) {
    let content = readFileSync(file, "utf8").replace(/\r\n/g, "\n");
    const cfgTest = content.indexOf("#[cfg(test)]");
    if (cfgTest >= 0) content = content.slice(0, cfgTest);
    const rel = path.relative(REPO_ROOT, file);
    for (const match of content.matchAll(rustTrPattern)) {
      const key = match[2] !== undefined ? match[2] : unescapeQuoted(match[3]);
      const translated = poMap.get(key);
      if (!translated || !translated.trim()) {
        missingRustTr.push(`${rel}: ${JSON.stringify(key)}`);
      }
    }
  }
  assert.deepEqual(missingRustTr, [], `Missing/untranslated Rust tr/message strings in clippy-slint.po:\n${missingRustTr.join("\n")}`);

  const placeholderMismatches = [];
  const extractPlaceholders = (text) => Array.from(new Set(text.match(/\{\d+\}/g) ?? [])).sort();
  for (const [msgid, msgstr] of poMap.entries()) {
    if (!msgstr.trim()) continue;
    const expected = extractPlaceholders(msgid);
    const actual = extractPlaceholders(msgstr);
    if (expected.join(",") !== actual.join(",")) {
      placeholderMismatches.push(`${JSON.stringify(msgid)} expects [${expected.join(", ")}], got [${actual.join(", ")}]`);
    }
  }
  assert.deepEqual(
    placeholderMismatches,
    [],
    `Placeholder mismatches in clippy-slint.po:\n${placeholderMismatches.join("\n")}`
  );
  assert.equal(poMap.get("OCR"), "OCR", 'Toolbar OCR translation must stay "OCR" (not "识字")');
});

test("regression catalog and shared golden fixtures stay well-formed", () => {
  const catalog = readRepoFile("docs/regression-catalog.md");
  for (const id of ["REG-01", "REG-02", "REG-03", "REG-04", "REG-05", "REG-06", "REG-07"]) {
    assert.ok(catalog.includes(id), `docs/regression-catalog.md missing ${id}`);
  }

  const directionCorpus = JSON.parse(readRepoFile("tests/fixtures/translate-direction-corpus.json"));
  assert.ok(Array.isArray(directionCorpus) && directionCorpus.length >= 12);

  const previewCorpus = JSON.parse(readRepoFile("tests/fixtures/preview-edge-cases.json"));
  assert.ok(Array.isArray(previewCorpus) && previewCorpus.length >= 10);
});

test("Capture and Pin toolbars expose Scan/OCR actions, preserve layout invariants, and share collision-free CanvasIcons", () => {
  const canvasTools = readRepoFile("apps/slint/ui/canvas-tools.slint");
  const canvasIconsBlock = extractBalancedBlock(canvasTools, "export global CanvasIcons");
  const iconEntries = new Map();
  for (const match of canvasIconsBlock.matchAll(/out property <string> ([\w-]+):\s*"([^"]+)";/g)) {
    iconEntries.set(match[1], match[2]);
  }
  const distinctTools = [
    "pen",
    "marker",
    "highlight",
    "edit",
    "picker",
    "crop",
    "mosaic",
    "blur",
    "spotlight",
    "step",
    "recognize",
    "scan",
    "formula",
    "watermark",
    "corner-radius",
    "snap",
    "redact",
    "more",
    "grip",
    "capsule",
    "pin",
    "save",
    "copy",
    "adjust",
  ];
  const seenPaths = new Map();
  for (const name of distinctTools) {
    const svg = iconEntries.get(name);
    assert.ok(svg, `CanvasIcons missing expected icon '${name}'`);
    assert.ok(!seenPaths.has(svg), `CanvasIcons '${name}' collides with '${seenPaths.get(svg)}'`);
    seenPaths.set(svg, name);
  }

  const capture = readRepoFile("apps/slint/ui/capture.slint");
  assert.match(capture, /label:\s*@tr\("OCR"\);\s*[\s\S]{0,120}?caption:\s*@tr\("OCR"\);\s*[\s\S]{0,120}?enabled:\s*root\.ocr-enabled[\s\S]{0,120}?root\.commit\(CaptureAction\.recognize\)/);
  assert.match(capture, /caption:\s*@tr\("QR"\);[\s\S]{0,260}?root\.scan-selection\(/);
  assert.match(capture, /caption:\s*@tr\("LaTeX"\);[\s\S]{0,120}?root\.commit\(CaptureAction\.formula\)/);
  assert.match(capture, /label:\s*@tr\("QR"\);\s*drawing:\s*root\.scan-icon;[\s\S]*?root\.scan-desktop\(/);
  assert.match(capture, /Smart redact[\s\S]*?root\.smart-redact\([\s\S]*?CanvasIcons\.redact/);
  for (const shared of ["CanvasIcons.pen", "CanvasIcons.highlight", "CanvasIcons.mosaic", "CanvasIcons.pin", "CanvasIcons.recognize", "CanvasIcons.scan", "CanvasIcons.formula", "CanvasIcons.save", "CanvasIcons.watermark", "CanvasIcons.corner-radius", "CanvasIcons.snap", "CanvasIcons.redact"]) {
    assert.ok(capture.includes(shared), `capture.slint should share ${shared}`);
  }

  const pins = readRepoFile("apps/slint/ui/pins.slint");
  assert.match(pins, /in property <bool> ocr-enabled:/);
  assert.match(pins, /component PinBarButton inherits SurfaceButton/);
  assert.match(pins, /top-bar\s*:=\s*Rectangle\s*\{[\s\S]{0,700}?height:\s*root\.top-bar-tight \? 34px : 38px;/);
  assert.doesNotMatch(pins, /background:\s*root\.editing\s*\?\s*ClippyTheme\.canvas-backdrop/);
  const editDock = extractBalancedBlock(pins, "edit-dock := Rectangle");
  const editBar = extractBalancedBlock(editDock, "UnifiedAnnotationBar");
  assert.match(editBar, /\bframeless:\s*true;/);
  assert.match(editBar, /\bshow-pin-actions:\s*true;/);
  assert.match(pins, /in property <bool> resize-transition:\s*false;/);
  assert.match(pins, /in property <length> image-offset-x:\s*0px;/);
  assert.match(pins, /in property <bool> edit-dock-overlay:\s*false;/);
  assert.match(pins, /in property <bool> edit-dock-detached:\s*false;/);
  assert.match(pins, /snap-fill:/);
  assert.match(pins, /UnifiedAnnotationBar\s*\{/);
  assert.match(pins, /CanvasAdjustmentsPopover\s*\{/);
  const pinEditBar = extractBalancedBlock(pins, "export component PinEditBarWindow inherits Window");
  assert.match(pinEditBar, /\bno-frame:\s*true;/);
  assert.match(pinEditBar, /\balways-on-top:\s*root\.above;/);
  assert.match(pinEditBar, /\bforward-focus:\s*keys;/);
  const pinEditBarKeys = extractBalancedBlock(pinEditBar, "keys := FocusScope");
  assert.match(pinEditBarKeys, /capture-key-pressed[\s\S]{0,300}?Key\.Escape/);
  assert.match(pinEditBarKeys, /key-pressed[\s\S]{0,80}?if root\.busy/);
  assert.match(pinEditBarKeys, /Key\.Delete/);
  assert.match(pinEditBarKeys, /event\.text == "z" \|\| event\.text == "Z"/);
  assert.match(pinEditBarKeys, /event\.text == "y" \|\| event\.text == "Y"/);
  assert.match(pinEditBarKeys, /event\.text == "c" \|\| event\.text == "C"/);
  assert.match(pinEditBarKeys, /event\.text == "s" \|\| event\.text == "S"/);
  const detachedBar = extractBalancedBlock(pinEditBar, "UnifiedAnnotationBar");
  assert.match(detachedBar, /\bframeless:\s*true;/);
  assert.match(detachedBar, /\bshow-pin-actions:\s*true;/);
  const pinAdjustments = extractBalancedBlock(pins, "export component PinAdjustmentsWindow inherits Window");
  assert.match(pinAdjustments, /\bno-frame:\s*true;/);
  assert.match(pinAdjustments, /\balways-on-top:\s*root\.above;/);
  assert.match(pinAdjustments, /\bforward-focus:\s*keys;/);
  assert.match(pinAdjustments, /Key\.Escape/);
  assert.match(pinAdjustments, /CanvasAdjustmentsPopover\s*\{[\s\S]{0,160}?frameless:\s*true;/);
  assert.doesNotMatch(pins, /in property <bool> pannable:/);
  assert.match(pins, /pixelated:\s*root\.zoom >= 4;/);
  assert.match(pins, /label:\s*@tr\("Recognize text"\);\s*[\s\S]{0,120}?icon:\s*CanvasIcons\.recognize;[\s\S]{0,120}?enabled:\s*!root\.busy && root\.ocr-enabled;[\s\S]{0,120}?root\.recognize-pin\(\)/);
  assert.match(pins, /label:\s*@tr\("Scan code"\);\s*[\s\S]{0,120}?icon:\s*CanvasIcons\.scan;[\s\S]{0,120}?root\.scan-pin\(\)/);
});

test("Slint windows enforce focus traps, StatusBanner wiring, Viewer OCR gating, CanvasIcons parity, and settings overflow guards", () => {
  const appWindow = readRepoFile("apps/slint/ui/app-window.slint");
  assert.match(appWindow, /export\s*\{\s*PinnedWindow,\s*PinEditBarWindow,\s*PinAdjustmentsWindow\s*\}\s*from\s*"pins\.slint";/);
  assert.match(appWindow, /if !root\.show-settings && root\.action-status != "": StatusBanner \{/);
  assert.match(appWindow, /dismiss => \{ root\.dismiss-action-status\(\); \}/);

  const editor = readRepoFile("apps/slint/ui/editor.slint");
  assert.match(editor, /in property <bool> ocr-enabled:/);
  assert.match(editor, /forward-focus:\s*viewer;/);

  const viewer = readRepoFile("apps/slint/ui/viewer.slint");
  assert.match(viewer, /in property <bool> ocr-enabled:/);
  assert.match(viewer, /forward-focus:\s*viewer-keys;/);
  assert.match(viewer, /viewer-tools\s*:=\s*UnifiedAnnotationBar\s*\{[\s\S]{0,120}?frameless:\s*true;/);
  assert.match(viewer, /enabled:\s*root\.output-ready && !root\.busy && root\.ocr-enabled;/);
  for (const shared of ["CanvasIcons.edit", "CanvasIcons.recognize", "CanvasIcons.scan", "CanvasIcons.copy", "CanvasIcons.save", "CanvasIcons.pin"]) {
    assert.ok(viewer.includes(shared), `viewer.slint should share ${shared}`);
  }

  const launcher = readRepoFile("apps/slint/ui/launcher.slint");
  for (const shared of ["CanvasIcons.recognize", "CanvasIcons.pin", "CanvasIcons.save", "CanvasIcons.scan", "CanvasIcons.edit", "CanvasIcons.adjust", "CanvasIcons.cancel"]) {
    assert.ok(launcher.includes(shared), `launcher.slint should share ${shared}`);
  }

  const workspaceGrid = readRepoFile("apps/slint/ui/workspace-grid.slint");
  for (const shared of ["CanvasIcons.text", "CanvasIcons.remove", "CanvasIcons.pin"]) {
    assert.ok(workspaceGrid.includes(shared), `workspace-grid.slint should share ${shared}`);
  }

  const vision = readRepoFile("apps/slint/ui/vision.slint");
  assert.match(vision, /forward-focus:\s*root-keys;/);
  assert.match(vision, /icon:\s*CanvasIcons\.recognize;/);
  assert.match(vision, /icon:\s*CanvasIcons\.scan;/);

  for (const winFile of ["recording.slint", "workspace.slint", "tools.slint", "capture.slint", "formula.slint"]) {
    const content = readRepoFile(`apps/slint/ui/${winFile}`);
    assert.match(content, /\bforward-focus:/, `${winFile} should set forward-focus`);
  }

  const settings = readRepoFile("apps/slint/ui/settings.slint");
  assert.match(settings, /horizontal-scrollbar-policy:\s*always-off;/);
  assert.match(settings, /text:\s*root\.models-dir-path;[^}]*\bwrap:\s*char-wrap;/);
  assert.match(settings, /text:\s*root\.update-view\.overview\.diagnostics-report;[^}]*\bwrap:\s*char-wrap;/);
});

test("REG-07: v2.1 capture, formula, vision, and canvas-tools UI invariants hold", () => {
  const capture = readRepoFile("apps/slint/ui/capture.slint");
  assert.match(capture, /in-out property <bool> watermark-include-date:\s*false;/);
  assert.match(capture, /in-out property <string> watermark-text:\s*"";/);
  assert.match(capture, /private property <bool> effect-pending:\s*root\.mosaic-pending \|\| root\.redact-pending;/);

  const formula = readRepoFile("apps/slint/ui/formula.slint");
  assert.match(formula, /\bmin-width:\s*700px;/);
  assert.match(formula, /preview-scroll\s*:=\s*ScrollView/);

  const vision = readRepoFile("apps/slint/ui/vision.slint");
  assert.match(vision, /in property <bool> can-cloud-retranslate;/);
  assert.match(vision, /root\.can-cloud-retranslate\s*\?\s*@tr\("Use Cloud"\)\s*:\s*@tr\("Translate"\)/);
  assert.match(vision, /root\.translate-cloud\(\)/);

  const canvasTools = readRepoFile("apps/slint/ui/canvas-tools.slint");
  for (const deadSymbol of ["CanvasToolGroup", "CanvasToolStrip", "CanvasAdjustmentsPanel"]) {
    assert.ok(!canvasTools.includes(deadSymbol), `canvas-tools.slint should not retain dead ${deadSymbol}`);
  }
  assert.ok(!capture.includes('label: @tr("Step badge")'), "capture.slint should not expose Step badge tool button");
  const unifiedBar = extractBalancedBlock(canvasTools, "export component UnifiedAnnotationBar inherits Rectangle");
  assert.ok(!unifiedBar.includes("icon: CanvasIcons.step;"), "UnifiedAnnotationBar should not expose Step tool button");
});
