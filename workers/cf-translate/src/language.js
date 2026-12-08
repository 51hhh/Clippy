export const AUTO_LANGUAGE = "auto";
export const DEFAULT_PRIORITY = ["zh-CN", "en"];

const TRADITIONAL_MARKERS = new Set([
  "zh-hant",
  "zh-tw",
  "zh-hk",
  "zh-mo",
]);

const FRENCH_MARKERS = new Set([
  "bonjour", "merci", "avec", "pour", "dans", "les", "des", "une", "est",
  "pas", "vous", "nous", "monde", "cette", "sont", "mais", "tout", "comme",
]);

const GERMAN_MARKERS = new Set([
  "guten", "morgen", "danke", "nicht", "und", "der", "die", "das", "ist",
  "ein", "eine", "mit", "für", "welt", "sind", "auch", "wie", "bitte",
]);

const SPANISH_MARKERS = new Set([
  "hola", "gracias", "buenos", "para", "por", "con", "los", "las", "una",
  "mundo", "como", "esta", "pero", "muy", "todos", "porque", "puede",
]);

const ENGLISH_MARKERS = new Set([
  "the", "and", "for", "with", "that", "this", "from", "are", "was", "have",
  "hello", "world", "please", "thank", "what", "when", "where", "which", "how",
  "you", "your", "not", "can", "will", "about", "into", "clip", "clipboard",
]);

/**
 * 规范化语言标签用于去重与比较；区分简体（zh-hans）与繁体（zh-hant）。
 */
export function normalizeLanguageKey(language) {
  const normalized = String(language ?? "")
    .trim()
    .replace(/_/g, "-")
    .toLowerCase();
  if (!normalized || normalized === AUTO_LANGUAGE) {
    return "";
  }
  for (const prefix of TRADITIONAL_MARKERS) {
    if (normalized === prefix || normalized.startsWith(`${prefix}-`)) {
      return "zh-hant";
    }
  }
  if (normalized === "zh" || normalized.startsWith("zh-")) {
    return "zh-hans";
  }
  return normalized.split("-")[0] ?? "";
}

export function sameLanguage(left, right) {
  const leftKey = normalizeLanguageKey(left);
  const rightKey = normalizeLanguageKey(right);
  return Boolean(leftKey) && leftKey === rightKey;
}

export function explicitLanguage(value) {
  const trimmed = String(value ?? "").trim();
  if (!trimmed || trimmed.toLowerCase() === AUTO_LANGUAGE) {
    return null;
  }
  return trimmed;
}

/**
 * 解析语言优先级列表（支持逗号/分号分隔字符串或数组），去重并保留先后顺序。
 */
export function parsePriorityList(raw) {
  const items = Array.isArray(raw)
    ? raw
    : String(raw ?? "").split(/[,;\n]/);
  const result = [];
  for (const item of items) {
    const clean = explicitLanguage(item);
    if (!clean) {
      continue;
    }
    if (!result.some((existing) => sameLanguage(existing, clean))) {
      result.push(clean);
    }
  }
  if (result.length === 0) {
    return [...DEFAULT_PRIORITY];
  }
  if (result.length === 1) {
    const counterpart = defaultCounterpart(result[0]);
    if (!sameLanguage(result[0], counterpart)) {
      result.push(counterpart);
    }
  }
  return result;
}

export function defaultCounterpart(language) {
  return normalizeLanguageKey(language) === "en" ? "zh-CN" : "en";
}

function isLatinLetter(cp) {
  return (cp >= 0x41 && cp <= 0x5a) || (cp >= 0x61 && cp <= 0x7a) || (cp >= 0xc0 && cp <= 0x24f);
}

function isTechnicalLatinToken(token) {
  if (/[_/\\{}!@#$%=<>:.0-9]/.test(token)) {
    return true;
  }
  const chars = Array.from(token);
  const isAsciiUpper = (ch) => ch >= "A" && ch <= "Z";
  const isAsciiLower = (ch) => ch >= "a" && ch <= "z";
  if (
    chars.length > 0 &&
    chars.every((ch) => isAsciiUpper(ch) || ch === "-") &&
    chars.some(isAsciiUpper)
  ) {
    return true;
  }
  for (let i = 0; i + 1 < chars.length; i += 1) {
    if (isAsciiLower(chars[i]) && isAsciiUpper(chars[i + 1])) {
      return true;
    }
  }
  for (let i = 0; i + 2 < chars.length; i += 1) {
    if (isAsciiUpper(chars[i]) && isAsciiUpper(chars[i + 1]) && isAsciiLower(chars[i + 2])) {
      return true;
    }
  }
  return false;
}

function countLatinProseChars(text) {
  const tokenPattern = /[A-Za-z\u00C0-\u024F0-9_/\\{}!@#$%=<>:.-]+/g;
  let prose = 0;
  for (const match of text.matchAll(tokenPattern)) {
    const trimmed = match[0].replace(/^[.:!?-]+|[.:!?-]+$/g, "");
    if (!trimmed || isTechnicalLatinToken(trimmed)) {
      continue;
    }
    for (const ch of trimmed) {
      if (isLatinLetter(ch.codePointAt(0))) {
        prose += 1;
      }
    }
  }
  return prose;
}

/**
 * 结合 Unicode 脚本与拉丁高频词/重音符粗判文本语种。
 * 返回值可用于自动互转决策；纯数字/符号返回 null。
 */
export function detectLanguage(text) {
  const input = String(text ?? "");
  let latin = 0;
  let han = 0;
  let kana = 0;
  let hangul = 0;
  let cyrillic = 0;
  let arabic = 0;
  let frenchScore = 0;
  let germanScore = 0;
  let spanishScore = 0;

  for (const ch of input) {
    const cp = ch.codePointAt(0);
    if (isLatinLetter(cp)) {
      latin += 1;
    } else if ((cp >= 0x3041 && cp <= 0x3096) || (cp >= 0x30a1 && cp <= 0x30fa)) {
      kana += 1;
    } else if ((cp >= 0x3400 && cp <= 0x4dbf) || (cp >= 0x4e00 && cp <= 0x9fff) || (cp >= 0xf900 && cp <= 0xfaff)) {
      han += 1;
    } else if ((cp >= 0x1100 && cp <= 0x11ff) || (cp >= 0x3130 && cp <= 0x318f) || (cp >= 0xac00 && cp <= 0xd7af)) {
      hangul += 1;
    } else if (cp >= 0x400 && cp <= 0x4ff) {
      cyrillic += 1;
    } else if ((cp >= 0x600 && cp <= 0x6ff) || (cp >= 0x750 && cp <= 0x77f)) {
      arabic += 1;
    }

    if ("éèêëàâùûîïçœæÉÈÊËÀÂÙÛÎÏÇŒÆ".includes(ch)) {
      frenchScore += 2;
    }
    if ("äöüßÄÖÜ".includes(ch)) {
      germanScore += 2;
    }
    if ("ñÑ¿¡áíóúÁÍÓÚ".includes(ch)) {
      spanishScore += 2;
    }
  }

  if (kana > 0) {
    return "ja";
  }

  // 忽略代码路径/下划线/驼峰标识符等技术 token 中的拉丁字母，避免中英混排技术笔记被误判为英文。
  const latinProse = countLatinProseChars(input);
  const candidates = [
    ["ko", hangul * 3],
    ["zh", han * 3],
    ["ru", cyrillic],
    ["ar", arabic],
    ["latin", latinProse],
  ];
  candidates.sort((a, b) => b[1] - a[1]);
  const [topLang, topScore] = candidates[0];
  if (topScore > 0 && topLang !== "latin") {
    return topLang;
  }
  if (latin === 0) {
    return null;
  }

  const words = input
    .toLowerCase()
    .split(/[^a-zA-Z\u00C0-\u024F]+/)
    .filter(Boolean);
  let englishScore = 0;
  for (const word of words) {
    if (FRENCH_MARKERS.has(word)) frenchScore += 2;
    if (GERMAN_MARKERS.has(word)) germanScore += 2;
    if (SPANISH_MARKERS.has(word)) spanishScore += 2;
    if (ENGLISH_MARKERS.has(word)) englishScore += 2;
  }

  const latinCandidates = [
    ["fr", frenchScore],
    ["de", germanScore],
    ["es", spanishScore],
  ].sort((a, b) => b[1] - a[1]);

  const [bestOther, bestOtherScore] = latinCandidates[0];
  if (bestOtherScore >= 2 && bestOtherScore > englishScore) {
    return bestOther;
  }
  if (words.length > 0 && latin > 0) {
    return "en";
  }
  return null;
}

/**
 * 解析翻译方向：
 * 1. 若用户未指定明确 target（或 target=auto），或 auto 识别出的源语与目标相同，
 *    按 priority 列表从高到低挑选第一个与源语不同的语言，实现自动互转；
 * 2. 若用户显式指定且不与源语冲突，则保留用户 target。
 */
export function resolveDirection({ text, source, target, priority }) {
  const priorityList = parsePriorityList(priority);
  const explicitSource = explicitLanguage(source);
  const detectedSource = explicitSource ? null : detectLanguage(text);
  const effectiveSource = explicitSource ?? detectedSource;
  const explicitTarget = explicitLanguage(target);

  let resolvedTarget;
  if (explicitTarget) {
    if (effectiveSource && sameLanguage(effectiveSource, explicitTarget)) {
      resolvedTarget = pickFromPriority(priorityList, effectiveSource);
    } else {
      resolvedTarget = explicitTarget;
    }
  } else if (effectiveSource) {
    resolvedTarget = pickFromPriority(priorityList, effectiveSource);
  } else {
    resolvedTarget = priorityList[0];
  }

  return {
    source: explicitSource ?? AUTO_LANGUAGE,
    detectedSource: effectiveSource,
    target: resolvedTarget,
    priority: priorityList,
  };
}

function pickFromPriority(priorityList, effectiveSource) {
  return (
    priorityList.find((lang) => !sameLanguage(lang, effectiveSource)) ??
    defaultCounterpart(effectiveSource)
  );
}

/**
 * 将 BCP-47 语种标签转换为 M2M100 模型接受的 ISO 639-1 简码。
 */
export function toM2m100Lang(code) {
  const key = normalizeLanguageKey(code);
  if (!key) {
    return "";
  }
  if (key.startsWith("zh")) {
    return "zh";
  }
  return key;
}
