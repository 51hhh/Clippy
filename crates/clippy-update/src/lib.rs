use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
pub use semver::Version;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

#[cfg(target_os = "linux")]
pub mod appimage;
#[cfg(target_os = "linux")]
pub mod deb;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
#[path = "macos/bundle.rs"]
mod macos_bundle;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix_launch;
#[cfg(windows)]
pub mod windows;

const RELEASE_ENDPOINT: &str = env!("CLIPPY_RELEASE_ENDPOINT");
const RELEASE_ROOT: &str = env!("CLIPPY_RELEASE_ROOT");
const RELEASE_PUBLIC_KEY: &str = env!("CLIPPY_RELEASE_PUBLIC_KEY");
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installer {
    AppImage,
    Deb,
    Nsis,
    Msi,
    MacArm64,
    MacX64,
}

impl Installer {
    fn asset(self) -> (&'static str, &'static str) {
        match self {
            Self::AppImage => ("linux-x86_64", "amd64.AppImage"),
            Self::Deb => ("slint-linux-x86_64-deb", "linux-x64.deb"),
            Self::Nsis => ("windows-x86_64", "x64-setup.exe"),
            Self::Msi => ("slint-windows-x86_64-msi", "windows-x64.msi"),
            Self::MacArm64 => ("darwin-aarch64", "aarch64.app.tar.gz"),
            Self::MacX64 => ("darwin-x86_64", "x64.app.tar.gz"),
        }
    }

    fn file_name(self, version: &Version) -> String {
        format!("Clippy_{version}_{}", self.asset().1)
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("Could not contact the update server")]
    Network(#[source] Box<ureq::Error>),
    #[error("The update manifest is invalid")]
    Manifest(#[source] serde_json::Error),
    #[error("The update version is invalid")]
    Version(#[from] semver::Error),
    #[error("The release does not include the current installer format")]
    MissingInstaller,
    #[error("The update asset does not match the release and installer format")]
    InvalidAsset,
    #[error("The update signature is invalid")]
    Signature,
    #[error("The update installer exceeds the download limit")]
    TooLarge,
    #[error("The update download is incomplete")]
    Incomplete,
    #[error("Update download cancelled")]
    Cancelled,
    #[error("Could not prepare the update installer")]
    Io(#[from] io::Error),
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: String,
    platforms: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    signature: String,
}

pub struct Offer {
    installer: Installer,
    version: Version,
    url: String,
    signature: Signature,
    #[cfg(windows)]
    signature_envelope: String,
}

impl Offer {
    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn installer(&self) -> Installer {
        self.installer
    }
}

pub struct Release {
    version: Version,
    notes: String,
    platforms: HashMap<String, Asset>,
}

impl Release {
    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn notes(&self) -> &str {
        &self.notes
    }

    pub fn offer(&self, installer: Installer) -> Result<Offer, Error> {
        self.offer_at(installer, RELEASE_ROOT)
    }

    fn offer_at(&self, installer: Installer, release_root: &str) -> Result<Offer, Error> {
        let asset = self
            .platforms
            .get(installer.asset().0)
            .ok_or(Error::MissingInstaller)?;
        let version = &self.version;
        let file_name = installer.file_name(version);
        let url = format!("{release_root}/download/v{version}/{file_name}");
        if asset.url != url {
            return Err(Error::InvalidAsset);
        }
        let signature =
            decode_envelope(&asset.signature, Signature::decode).ok_or(Error::Signature)?;
        let signed_file = signature
            .trusted_comment()
            .split_once("\tfile:")
            .map(|(_, name)| name);
        if signed_file != Some(file_name.as_str()) {
            return Err(Error::InvalidAsset);
        }
        Ok(Offer {
            installer,
            version: version.clone(),
            url,
            signature,
            #[cfg(windows)]
            signature_envelope: asset.signature.trim().to_owned(),
        })
    }
}

pub struct VerifiedInstaller {
    _directory: TempDir,
    path: PathBuf,
    installer: Installer,
    version: Version,
    #[cfg(target_os = "macos")]
    signature: Box<Signature>,
    #[cfg(windows)]
    signature_envelope: String,
}

impl VerifiedInstaller {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn installer(&self) -> Installer {
        self.installer
    }

    pub fn version(&self) -> &Version {
        &self.version
    }
}

fn release_request(
    url: &str,
    timeout: Duration,
) -> Result<ureq::http::Response<ureq::Body>, Error> {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(4)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent();
    agent
        .get(url)
        .header("User-Agent", "Clippy")
        .call()
        .map_err(|error| Error::Network(Box::new(error)))
}

pub fn check(current: &Version) -> Result<Option<Release>, Error> {
    let mut response = release_request(RELEASE_ENDPOINT, Duration::from_secs(20))?;
    if response.status() == ureq::http::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    let manifest = response
        .body_mut()
        .with_config()
        .limit(MAX_MANIFEST_BYTES)
        .read_to_vec()
        .map_err(|error| Error::Network(Box::new(error)))?;
    release_from_manifest(&manifest, current)
}

fn release_from_manifest(bytes: &[u8], current: &Version) -> Result<Option<Release>, Error> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(Error::Manifest)?;
    let version = Version::parse(
        manifest
            .version
            .strip_prefix('v')
            .unwrap_or(&manifest.version),
    )?;
    if !version.pre.is_empty() || !version.cmp_precedence(current).is_gt() {
        return Ok(None);
    }
    Ok(Some(Release {
        version,
        notes: manifest.notes,
        platforms: manifest.platforms,
    }))
}

fn decode_envelope<T>(
    encoded: &str,
    decode: impl FnOnce(&str) -> Result<T, minisign_verify::Error>,
) -> Option<T> {
    let bytes = STANDARD.decode(encoded.trim()).ok()?;
    decode(std::str::from_utf8(&bytes).ok()?).ok()
}

pub fn download(
    offer: &Offer,
    staging_parent: &Path,
    progress: impl FnMut(u64, Option<u64>) -> ControlFlow<()>,
) -> Result<VerifiedInstaller, Error> {
    let key = decode_envelope(RELEASE_PUBLIC_KEY, PublicKey::decode)
        .expect("打包时固定的稳定频道公钥是有效的");
    let response = release_request(&offer.url, Duration::from_secs(600))?;
    let body = response.into_body();
    let length = body.content_length();
    verify_to_disk(
        offer,
        &key,
        staging_parent,
        body.into_reader(),
        length,
        progress,
    )
}

fn verify_to_disk(
    offer: &Offer,
    key: &PublicKey,
    staging_parent: &Path,
    mut source: impl Read,
    length: Option<u64>,
    mut progress: impl FnMut(u64, Option<u64>) -> ControlFlow<()>,
) -> Result<VerifiedInstaller, Error> {
    if length.is_some_and(|size| size > MAX_INSTALLER_BYTES) {
        return Err(Error::TooLarge);
    }
    let mut verifier = key
        .verify_stream(&offer.signature)
        .map_err(|_| Error::Signature)?;
    let mut staging = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staging.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let directory = staging
        .prefix(".clippy-update-")
        .tempdir_in(staging_parent)?;
    let path = directory
        .path()
        .join(offer.installer.file_name(&offer.version));
    let mut output = File::create_new(&path)?;
    let mut count = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        if progress(count, length).is_break() {
            return Err(Error::Cancelled);
        }
        let size = source.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        count += size as u64;
        if count > MAX_INSTALLER_BYTES {
            return Err(Error::TooLarge);
        }
        output.write_all(&buffer[..size])?;
        verifier.update(&buffer[..size]);
    }
    if length.is_some_and(|size| size != count) {
        return Err(Error::Incomplete);
    }
    verifier.finalize().map_err(|_| Error::Signature)?;
    output.sync_all()?;
    Ok(VerifiedInstaller {
        _directory: directory,
        path,
        installer: offer.installer,
        version: offer.version.clone(),
        #[cfg(target_os = "macos")]
        signature: Box::new(offer.signature.clone()),
        #[cfg(windows)]
        signature_envelope: offer.signature_envelope.clone(),
    })
}

#[cfg(any(windows, test))]
pub(crate) fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return rest.to_owned();
        }
    }
    raw.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SIGNATURE: &str = include_str!("../tests/fixtures/appimage-signature.txt");
    const PUBLIC_KEY: &str = include_str!("../tests/fixtures/signing-public-key.txt");
    const PAYLOAD: &[u8] = b"clippy signed update fixture\n";
    const ROOT: &str = "https://github.com/example/clippy/releases";

    fn current() -> Version {
        Version::new(0, 2, 0)
    }

    fn manifest(version: &str, installer: Installer) -> serde_json::Value {
        let file = installer.file_name(&Version::parse(version).unwrap());
        json!({
            "version": version,
            "notes": "Sample release notes",
            "platforms": {
                (installer.asset().0): {
                    "url": format!("{ROOT}/download/v{version}/{file}"),
                    "signature": SIGNATURE,
                }
            },
        })
    }

    fn parse(value: &serde_json::Value, kind: Installer) -> Result<Option<Offer>, Error> {
        release_from_manifest(value.to_string().as_bytes(), &current())?
            .map(|release| release.offer_at(kind, ROOT))
            .transpose()
    }

    fn fixture() -> (Offer, PublicKey, TempDir) {
        let offer = parse(&manifest("0.2.1", Installer::AppImage), Installer::AppImage)
            .unwrap()
            .unwrap();
        let key = decode_envelope(PUBLIC_KEY, PublicKey::decode).unwrap();
        (offer, key, tempfile::tempdir().unwrap())
    }

    #[test]
    fn stable_updates_follow_semver_precedence() {
        for version in ["0.1.21", "0.2.0", "0.2.0+z", "0.2.1-rc.1"] {
            let old = json!({"version": version, "platforms": {}});
            assert!(parse(&old, Installer::Deb).unwrap().is_none(), "{version}");
        }
        let rc = Version::parse("0.2.1-rc.2").unwrap();
        let stable = manifest("0.2.1", Installer::AppImage);
        assert!(release_from_manifest(stable.to_string().as_bytes(), &rc)
            .unwrap()
            .is_some());
    }

    #[test]
    fn requested_installer_format_and_release_url_must_match() {
        let mut release = manifest("0.2.1", Installer::AppImage);
        for format in [Installer::Deb, Installer::Msi, Installer::MacArm64] {
            assert!(matches!(
                parse(&release, format),
                Err(Error::MissingInstaller)
            ));
        }
        release["platforms"]["linux-x86_64"]["url"] = json!(
            "https://github.com/other/clippy/releases/download/v0.2.1/Clippy_0.2.1_amd64.AppImage"
        );
        assert!(matches!(
            parse(&release, Installer::AppImage),
            Err(Error::InvalidAsset)
        ));
    }

    #[test]
    fn a_newer_version_or_wrong_installer_cannot_reuse_an_old_assets_signature() {
        for (version, installer) in [
            ("0.2.2", Installer::AppImage),
            ("0.2.1", Installer::Deb),
            ("0.2.1", Installer::Msi),
        ] {
            assert!(matches!(
                parse(&manifest(version, installer), installer),
                Err(Error::InvalidAsset)
            ));
        }
    }

    #[test]
    fn installer_is_owned_only_after_streaming_verification() {
        let (offer, key, directory) = fixture();
        let mut counts = Vec::new();
        let verified = verify_to_disk(
            &offer,
            &key,
            directory.path(),
            PAYLOAD,
            Some(PAYLOAD.len() as u64),
            |count, _| {
                counts.push(count);
                ControlFlow::Continue(())
            },
        )
        .unwrap();
        assert_eq!(verified.version(), &Version::new(0, 2, 1));
        assert_eq!(verified.installer(), Installer::AppImage);
        assert_eq!(std::fs::read(verified.path()).unwrap(), PAYLOAD);
        assert_eq!(counts, [0, PAYLOAD.len() as u64]);
        let path = verified.path().to_owned();
        drop(verified);
        assert!(!path.exists());
    }

    #[test]
    fn failed_and_cancelled_downloads_leave_no_temporary_installer() {
        let (offer, key, directory) = fixture();
        let target = directory.path();
        let keep_going = |_, _| ControlFlow::Continue(());
        assert!(matches!(
            verify_to_disk(&offer, &key, target, &PAYLOAD[1..], None, keep_going),
            Err(Error::Signature)
        ));
        assert!(matches!(
            verify_to_disk(&offer, &key, target, PAYLOAD, Some(999), keep_going),
            Err(Error::Incomplete)
        ));
        assert!(matches!(
            verify_to_disk(
                &offer,
                &key,
                target,
                PAYLOAD,
                Some(MAX_INSTALLER_BYTES + 1),
                keep_going
            ),
            Err(Error::TooLarge)
        ));
        let cancellation = verify_to_disk(&offer, &key, target, PAYLOAD, None, |count, _| {
            if count == 0 {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        assert!(matches!(cancellation, Err(Error::Cancelled)));
        assert_eq!(target.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn strip_windows_verbatim_prefix_removes_extended_path_markers() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\alice\Clippy.msi"),
            r"C:\Users\alice\Clippy.msi"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\Clippy.msi"),
            r"\\server\share\Clippy.msi"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"C:\Users\alice\Clippy.msi"),
            r"C:\Users\alice\Clippy.msi"
        );
    }
}
