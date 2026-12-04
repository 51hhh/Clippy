use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const DETECTOR: &str = "pp-ocrv6_small_det.onnx";
pub const RECOGNIZER: &str = "pp-ocrv6_small_rec.onnx";
pub const DICTIONARY: &str = "ppocrv6_dict.txt";
pub const LINE_ORIENTATION: &str = "line-orientation.onnx";
pub const DOCUMENT_ORIENTATION: &str = "document-orientation.onnx";
pub const EDGE_MANIFEST: &str = "ocr-edge.json";
const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(target_os = "linux")]
pub const RUNTIME: &str = "libonnxruntime.so";
#[cfg(target_os = "macos")]
pub const RUNTIME: &str = "libonnxruntime.dylib";
#[cfg(windows)]
pub const RUNTIME: &str = "onnxruntime.dll";

pub fn verify_models(directory: &Path) -> Result<(), String> {
    for (name, _, expected) in model_pins() {
        verify_model_digest(directory, name, expected)?;
    }
    Ok(())
}

pub fn verify_model(directory: &Path, name: &str) -> Result<(), String> {
    verify_model_digest(directory, name, pinned_digest(name)?)
}

pub fn verified_model_bytes(directory: &Path, name: &str) -> Result<Vec<u8>, String> {
    read_verified_model_bytes(&directory.join(name), name, pinned_digest(name)?)
}

pub fn document_orientation_model(path: &Path) -> Result<Vec<u8>, String> {
    read_verified_model_bytes(
        path,
        DOCUMENT_ORIENTATION,
        pinned_digest(DOCUMENT_ORIENTATION)?,
    )
}

fn verify_model_digest(directory: &Path, name: &str, expected: &str) -> Result<(), String> {
    let actual = model_hash(&directory.join(name))
        .map_err(|error| format!("Cannot read OCR model {name}: {error}"))?;
    if actual != expected {
        return Err(format!("OCR model checksum mismatch: {name}"));
    }
    Ok(())
}

fn read_verified_model_bytes(path: &Path, name: &str, expected: &str) -> Result<Vec<u8>, String> {
    let bytes =
        model_bytes(path).map_err(|error| format!("Cannot read OCR model {name}: {error}"))?;
    if format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err(format!("OCR model checksum mismatch: {name}"));
    }
    Ok(bytes)
}

fn pinned_digest(name: &str) -> Result<&'static str, String> {
    model_pins()
        .into_iter()
        .find(|(pinned, _, _)| *pinned == name)
        .map(|(_, _, expected)| expected)
        .ok_or_else(|| format!("Unknown OCR model: {name}"))
}

fn model_pins() -> [(&'static str, &'static str, &'static str); 5] {
    serde_json::from_str(include_str!("../models.json")).expect("模型清单随程序构建")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EdgeManifest {
    path: PathBuf,
    sha256: String,
}

fn normalize_sha256(value: &str) -> Result<String, String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid EdgeGNN manifest: sha256 must be 64 hex characters".into());
    }
    Ok(value.to_ascii_lowercase())
}

fn read_edge_manifest(manifest: &Path) -> Result<Option<EdgeManifest>, String> {
    const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
    if !manifest.is_absolute() {
        return Err("Expected an absolute EdgeGNN manifest path".into());
    }
    let file = match File::open(manifest) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Cannot open the EdgeGNN manifest: {error}")),
    };
    let metadata = file
        .metadata()
        .map_err(|error| format!("Cannot open the EdgeGNN manifest: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err("Expected a regular EdgeGNN manifest within the file budget".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read the EdgeGNN manifest: {error}"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("EdgeGNN manifest exceeds the file budget".into());
    }
    let mut model: EdgeManifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid EdgeGNN manifest: {error}"))?;
    if !model.path.is_absolute() {
        return Err("Expected an absolute EdgeGNN model path".into());
    }
    model.sha256 = normalize_sha256(&model.sha256)?;
    Ok(Some(model))
}

pub fn verify_edge_model(manifest: &Path) -> Result<bool, String> {
    let Some(model) = read_edge_manifest(manifest)? else {
        return Ok(false);
    };
    let actual = model_hash(&model.path)
        .map_err(|error| format!("Cannot read the EdgeGNN model: {error}"))?;
    if actual != model.sha256 {
        return Err("EdgeGNN model checksum mismatch".into());
    }
    Ok(true)
}

pub fn edge_model(manifest: &Path) -> Result<Option<Vec<u8>>, String> {
    let Some(model) = read_edge_manifest(manifest)? else {
        return Ok(None);
    };
    let weights = model_bytes(&model.path)
        .map_err(|error| format!("Cannot read the EdgeGNN model: {error}"))?;
    if format!("{:x}", Sha256::digest(&weights)) != model.sha256 {
        return Err("EdgeGNN model checksum mismatch".into());
    }
    Ok(Some(weights))
}

fn model_hash(path: &Path) -> io::Result<String> {
    let mut digest = Sha256::new();
    let bytes = io::copy(&mut model_reader(path)?, &mut digest)?;
    check_model_size(bytes)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn model_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    model_reader(path)?.read_to_end(&mut bytes)?;
    check_model_size(bytes.len() as u64)?;
    Ok(bytes)
}

fn model_reader(path: &Path) -> io::Result<io::Take<File>> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular model file",
        ));
    }
    check_model_size(metadata.len())?;
    Ok(file.take(MAX_MODEL_BYTES + 1))
}

fn check_model_size(bytes: u64) -> io::Result<()> {
    if !(1..=MAX_MODEL_BYTES).contains(&bytes) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a non-empty model within the file budget",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "clippy-ocr-bundle-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn model_pins_load_and_verified_bytes_reject_missing_or_corrupt_files() {
        assert_eq!(model_pins().len(), 5);
        let dir = TempDir::new();
        assert!(verified_model_bytes(&dir.0, DETECTOR).is_err());
        fs::write(dir.0.join(DETECTOR), b"tampered").unwrap();
        assert_eq!(
            verified_model_bytes(&dir.0, DETECTOR).unwrap_err(),
            format!("OCR model checksum mismatch: {DETECTOR}")
        );
    }

    #[test]
    fn edge_manifest_validates_paths_hex_format_and_streaming_checksum() {
        let dir = TempDir::new();
        let manifest = dir.0.join(EDGE_MANIFEST);
        assert!(!verify_edge_model(&manifest).unwrap());
        assert!(verify_edge_model(Path::new("relative/ocr-edge.json")).is_err());

        let model_path = dir.0.join("edge.onnx");
        let weights = b"fake-onnx-weights";
        fs::write(&model_path, weights).unwrap();
        let digest = format!("{:x}", Sha256::digest(weights)).to_ascii_uppercase();

        fs::write(
            &manifest,
            serde_json::json!({ "path": "relative.onnx", "sha256": digest }).to_string(),
        )
        .unwrap();
        assert!(verify_edge_model(&manifest).is_err());

        fs::write(
            &manifest,
            serde_json::json!({ "path": &model_path, "sha256": "REPLACE_WITH_SHA" }).to_string(),
        )
        .unwrap();
        assert!(verify_edge_model(&manifest).unwrap_err().contains("64 hex"));

        fs::write(
            &manifest,
            serde_json::json!({ "path": &model_path, "sha256": digest }).to_string(),
        )
        .unwrap();
        assert!(verify_edge_model(&manifest).unwrap());
        assert_eq!(
            edge_model(&manifest).unwrap().as_deref(),
            Some(&weights[..])
        );

        fs::write(&model_path, b"different-weights").unwrap();
        assert_eq!(
            verify_edge_model(&manifest).unwrap_err(),
            "EdgeGNN model checksum mismatch"
        );
    }
}
