use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

pub const DETECTOR: &str = "pp-ocrv6_small_det.onnx";
pub const RECOGNIZER: &str = "pp-ocrv6_small_rec.onnx";
pub const DICTIONARY: &str = "ppocrv6_dict.txt";
pub const LINE_ORIENTATION: &str = "line-orientation.onnx";
pub const DOCUMENT_ORIENTATION: &str = "document-orientation.onnx";
const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(target_os = "linux")]
pub const RUNTIME: &str = "libonnxruntime.so";
#[cfg(target_os = "macos")]
pub const RUNTIME: &str = "libonnxruntime.dylib";
#[cfg(windows)]
pub const RUNTIME: &str = "onnxruntime.dll";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrModelPin {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

pub fn model_pins() -> Vec<OcrModelPin> {
    raw_model_pins()
        .into_iter()
        .map(|(name, url, sha256)| OcrModelPin { name, url, sha256 })
        .collect()
}

pub fn models_installed(directory: &Path) -> bool {
    verify_models(directory).is_ok()
}

pub fn verify_models(directory: &Path) -> Result<(), String> {
    for (name, _, expected) in raw_model_pins() {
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
    raw_model_pins()
        .into_iter()
        .find(|(pinned, _, _)| *pinned == name)
        .map(|(_, _, expected)| expected)
        .ok_or_else(|| format!("Unknown OCR model: {name}"))
}

fn raw_model_pins() -> [(&'static str, &'static str, &'static str); 5] {
    serde_json::from_str(include_str!("../models.json")).expect("模型清单随程序构建")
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
    use std::path::PathBuf;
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
        assert!(!models_installed(&dir.0));
        assert!(verified_model_bytes(&dir.0, DETECTOR).is_err());
        fs::write(dir.0.join(DETECTOR), b"tampered").unwrap();
        assert_eq!(
            verified_model_bytes(&dir.0, DETECTOR).unwrap_err(),
            format!("OCR model checksum mismatch: {DETECTOR}")
        );
    }
}
