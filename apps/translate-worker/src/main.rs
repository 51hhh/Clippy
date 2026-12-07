use ct2rs::{Config, Tokenizer, TranslationOptions, Translator};
use sentencepiece::SentencePieceProcessor;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 60;

struct ArgosTokenizer {
    processor: SentencePieceProcessor,
}

impl ArgosTokenizer {
    fn open(path: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            processor: SentencePieceProcessor::open(path)?,
        })
    }
}

impl Tokenizer for ArgosTokenizer {
    fn encode(&self, input: &str) -> anyhow::Result<Vec<String>> {
        // CTranslate2 的 Argos model/config.json 已设置 add_source_bos / add_source_eos，
        // 这里不能再重复追加 </s>，否则会影响解码质量。
        Ok(self
            .processor
            .encode(input)?
            .into_iter()
            .map(|piece| piece.piece)
            .collect())
    }

    fn decode(&self, tokens: Vec<String>) -> anyhow::Result<String> {
        // 与上游 Argos SentencePieceTokenizer 一致：decode_pieces 后显式把 U+2581 还原为空格。
        Ok(self
            .processor
            .decode_pieces(&tokens)?
            .replace('\u{2581}', " "))
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WorkerRequest {
    Translate {
        id: u64,
        source: String,
        target: String,
        text: String,
    },
    Shutdown,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct WorkerReply {
    id: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    translated_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl WorkerReply {
    fn success(id: u64, translated_text: String) -> Self {
        Self {
            id,
            ok: true,
            translated_text: Some(translated_text),
            code: None,
            error: None,
        }
    }

    fn failure(id: u64, code: &str, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            translated_text: None,
            code: Some(code.to_string()),
            error: Some(error.into()),
        }
    }
}

struct CliArgs {
    models_dir: PathBuf,
    idle_timeout: Duration,
}

struct Engine {
    models_dir: PathBuf,
    translators: HashMap<String, Translator<ArgosTokenizer>>,
}

impl Engine {
    fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            translators: HashMap::new(),
        }
    }

    fn translate(
        &mut self,
        source: &str,
        target: &str,
        text: &str,
    ) -> Result<String, (&'static str, String)> {
        if text.trim().is_empty() {
            return Err(("empty_input", "Translation input is empty".to_string()));
        }
        let pair = normalize_pair(source, target).ok_or_else(|| {
            (
                "unsupported_language_pair",
                format!("Unsupported offline language pair: {source} -> {target}"),
            )
        })?;
        let translator = self.translator_for(pair)?;
        translate_preserving_lines(translator, text)
            .map_err(|error| ("internal", error.to_string()))
    }

    fn translator_for(
        &mut self,
        pair: &'static str,
    ) -> Result<&Translator<ArgosTokenizer>, (&'static str, String)> {
        if !self.translators.contains_key(pair) {
            let pair_dir = self.models_dir.join(pair);
            let (ct2_dir, sp_path) = resolve_model_paths(&pair_dir).ok_or_else(|| {
                (
                    "model_not_installed",
                    format!("Offline translation model is not installed for {pair}"),
                )
            })?;
            let tokenizer = ArgosTokenizer::open(&sp_path).map_err(|error| {
                (
                    "internal",
                    format!("Failed to load SentencePiece tokenizer: {error}"),
                )
            })?;
            let translator = Translator::with_tokenizer(&ct2_dir, tokenizer, &Config::default())
                .map_err(|error| {
                    (
                        "internal",
                        format!("Failed to load CTranslate2 model: {error}"),
                    )
                })?;
            self.translators.insert(pair.to_string(), translator);
        }
        Ok(self.translators.get(pair).expect("translator inserted"))
    }
}

fn normalize_pair(source: &str, target: &str) -> Option<&'static str> {
    let src = normalize_lang(source)?;
    let tgt = normalize_lang(target)?;
    match (src, tgt) {
        ("en", "zh") => Some("en-zh"),
        ("zh", "en") => Some("zh-en"),
        _ => None,
    }
}

fn normalize_lang(code: &str) -> Option<&'static str> {
    let normalized = code.trim().replace('_', "-").to_ascii_lowercase();
    if normalized == "en" || normalized.starts_with("en-") {
        Some("en")
    } else if normalized == "zh" || normalized.starts_with("zh-") {
        Some("zh")
    } else {
        None
    }
}

fn resolve_model_paths(pair_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let ct2_dir = if pair_dir.join("model").join("model.bin").is_file() {
        pair_dir.join("model")
    } else if pair_dir.join("model.bin").is_file() {
        pair_dir.to_path_buf()
    } else {
        return None;
    };
    let sp_path = [
        pair_dir.join("sentencepiece.model"),
        ct2_dir.join("sentencepiece.model"),
    ]
    .into_iter()
    .find(|path| path.is_file())?;
    Some((ct2_dir, sp_path))
}

fn translate_preserving_lines(
    translator: &Translator<ArgosTokenizer>,
    text: &str,
) -> Result<String, String> {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut positions = Vec::new();
    let mut batch = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            positions.push(idx);
            batch.push(trimmed);
        }
    }
    if batch.is_empty() {
        return Err("Translation input is empty".to_string());
    }

    let options = TranslationOptions {
        beam_size: 4,
        length_penalty: 0.2,
        replace_unknowns: true,
        ..Default::default()
    };
    let translated = translator
        .translate_batch(&batch, &options, None)
        .map_err(|error| error.to_string())?;
    if translated.len() != positions.len() {
        return Err("Unexpected translation batch output length".to_string());
    }

    let mut output_lines: Vec<String> = lines.iter().map(|line| (*line).to_string()).collect();
    for (idx, (piece, _score)) in positions.into_iter().zip(translated) {
        output_lines[idx] = clean_decoded_text(&piece);
    }
    Ok(output_lines.join("\n"))
}

fn clean_decoded_text(text: &str) -> String {
    text.replace("<s>", "")
        .replace("</s>", "")
        .replace("<unk>", "")
        .replace('\u{2581}', " ")
        .trim()
        .to_string()
}

fn parse_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().skip(1).map(Into::into);
    let mut models_dir = None;
    let mut idle_timeout_secs = DEFAULT_IDLE_TIMEOUT_SECS;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--models-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "Missing value for --models-dir".to_string())?;
                models_dir = Some(PathBuf::from(value));
            }
            "--idle-timeout-secs" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "Missing value for --idle-timeout-secs".to_string())?;
                idle_timeout_secs = value
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid --idle-timeout-secs: {value}"))?;
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
    }

    let models_dir = models_dir.ok_or_else(|| "--models-dir is required".to_string())?;
    Ok(CliArgs {
        models_dir,
        idle_timeout: Duration::from_secs(idle_timeout_secs),
    })
}

fn spawn_stdin_reader() -> mpsc::Receiver<Option<String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(text) => {
                    if tx.send(Some(text)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None);
    });
    rx
}

fn write_reply(writer: &mut BufWriter<io::StdoutLock<'_>>, reply: &WorkerReply) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, reply).map_err(io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn main() {
    let args = match parse_args(std::env::args()) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("clippy-translate-worker: {error}");
            std::process::exit(2);
        }
    };

    let mut engine = Engine::new(args.models_dir);
    let rx = spawn_stdin_reader();
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    while let Ok(Some(line)) = rx.recv_timeout(args.idle_timeout) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request: WorkerRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(error) => {
                let _ = write_reply(
                    &mut writer,
                    &WorkerReply::failure(0, "invalid_request", error.to_string()),
                );
                continue;
            }
        };

        match request {
            WorkerRequest::Shutdown => break,
            WorkerRequest::Translate {
                id,
                source,
                target,
                text,
            } => {
                let reply = match engine.translate(&source, &target, &text) {
                    Ok(translated) => WorkerReply::success(id, translated),
                    Err((code, message)) => WorkerReply::failure(id, code, message),
                };
                if write_reply(&mut writer, &reply).is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_args_and_rejects_missing_models_dir() {
        let parsed = parse_args([
            "clippy-translate-worker",
            "--models-dir",
            "/tmp/models",
            "--idle-timeout-secs",
            "15",
        ])
        .unwrap();
        assert_eq!(parsed.models_dir, PathBuf::from("/tmp/models"));
        assert_eq!(parsed.idle_timeout, Duration::from_secs(15));
        assert!(parse_args(["clippy-translate-worker"]).is_err());
    }

    #[test]
    fn protocol_messages_round_trip_expected_wire_format() {
        let req: WorkerRequest = serde_json::from_str(
            r#"{"type":"translate","id":7,"source":"en","target":"zh","text":"Hello"}"#,
        )
        .unwrap();
        assert_eq!(
            req,
            WorkerRequest::Translate {
                id: 7,
                source: "en".into(),
                target: "zh".into(),
                text: "Hello".into(),
            }
        );

        let shutdown: WorkerRequest = serde_json::from_str(r#"{"type":"shutdown"}"#).unwrap();
        assert_eq!(shutdown, WorkerRequest::Shutdown);

        let reply = WorkerReply::success(7, "你好".into());
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({
                "id": 7,
                "ok": true,
                "translated_text": "你好",
            })
        );
    }

    #[test]
    fn normalizes_supported_pairs_and_rejects_invalid_pairs() {
        assert_eq!(normalize_pair("en-US", "zh_Hans"), Some("en-zh"));
        assert_eq!(normalize_pair("zh-CN", "en"), Some("zh-en"));
        assert_eq!(normalize_pair("en", "en"), None);
        assert_eq!(normalize_pair("fr", "zh"), None);
    }

    #[test]
    fn clean_decoded_text_strips_sentencepiece_control_tokens() {
        assert_eq!(clean_decoded_text("<s> 你好，世界 </s>"), "你好，世界");
    }
}
