use std::{env, fs, path::PathBuf};

fn main() {
    let config = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo 提供 crate 目录"))
        .join("../../apps/legacy-tauri/native/tauri.conf.json");
    println!("cargo:rerun-if-changed={}", config.display());
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(config).expect("读取正式稳定频道配置"))
            .expect("发行配置是有效的 JSON");
    let updater = &config["plugins"]["updater"];
    let endpoint = updater["endpoints"][0]
        .as_str()
        .expect("稳定频道包含清单地址");
    let releases = endpoint
        .strip_suffix("/latest/download/latest.json")
        .expect("稳定频道使用 GitHub Releases 清单");
    assert!(
        releases.starts_with("https://github.com/") && releases.ends_with("/releases"),
        "稳定发行源必须使用 GitHub HTTPS"
    );
    let key = updater["pubkey"].as_str().expect("稳定频道包含公钥");
    println!("cargo:rustc-env=CLIPPY_RELEASE_ENDPOINT={endpoint}");
    println!("cargo:rustc-env=CLIPPY_RELEASE_ROOT={releases}");
    println!("cargo:rustc-env=CLIPPY_RELEASE_PUBLIC_KEY={key}");
}
