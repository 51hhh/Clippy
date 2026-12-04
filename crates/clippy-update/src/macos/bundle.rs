use crate::{Error, Installer, Version, MAX_INSTALLER_BYTES};
use flate2::read::MultiGzDecoder;
use minisign_verify::{PublicKey, Signature, StreamVerifier};
use serde::Deserialize;
use std::{
    fs::{self, File, Permissions},
    io::{self, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path},
};

pub(super) const NAME: &str = "Clippy.app";
pub(super) const EXECUTABLE: &str = "Contents/MacOS/clippy-app";
const MAX_EXPANDED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 64 * 1024;

struct SignedReader<'a, R> {
    source: R,
    verifier: StreamVerifier<'a>,
}

impl<R: Read> Read for SignedReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = self.source.read(buffer)?;
        self.verifier.update(&buffer[..size]);
        Ok(size)
    }
}

pub(super) fn unpack_signed(
    source: impl Read,
    destination: &Path,
    key: &PublicKey,
    signature: &Signature,
) -> Result<(), Error> {
    let verifier = key.verify_stream(signature).map_err(|_| Error::Signature)?;
    let mut archive = SignedReader {
        source: source.take(MAX_INSTALLER_BYTES + 1),
        verifier,
    };
    unpack(&mut archive, destination, MAX_EXPANDED_BYTES)?;
    io::copy(&mut archive, &mut io::sink())?;
    if archive.source.limit() == 0 {
        return Err(Error::TooLarge);
    }
    archive.verifier.finalize().map_err(|_| Error::Signature)
}

fn unpack(source: impl Read, destination: &Path, limit: u64) -> io::Result<()> {
    let mut decoded = MultiGzDecoder::new(source).take(limit + 1);
    {
        let mut archive = tar::Archive::new(&mut decoded);
        for entry in archive.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            let path = entry.path()?;
            let mut components = path.components();
            if components.next() != Some(Component::Normal(NAME.as_ref()))
                || match components.next() {
                    None => !kind.is_dir(),
                    Some(component) => {
                        component != Component::Normal("Contents".as_ref())
                            || !components.all(|part| matches!(part, Component::Normal(_)))
                    }
                }
            {
                return Err(invalid("Unexpected path in the application archive"));
            }
            let target = destination.join(path);
            if kind.is_dir() {
                fs::create_dir_all(target)?;
            } else if kind.is_file() {
                let mode = if entry.header().mode()? & 0o111 == 0 {
                    0o644
                } else {
                    0o755
                };
                fs::create_dir_all(target.parent().expect("归档文件位于应用目录内"))?;
                let mut output = File::options()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(target)?;
                io::copy(&mut entry, &mut output)?;
                output.set_permissions(Permissions::from_mode(mode))?;
                output.sync_all()?;
            } else {
                return Err(invalid("Unexpected file type in the application archive"));
            }
        }
    }
    io::copy(&mut decoded, &mut io::sink())?;
    if decoded.limit() == 0 {
        return Err(invalid("The expanded application archive is too large"));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Info {
    #[serde(rename = "CFBundleIdentifier")]
    id: String,
    #[serde(rename = "CFBundleExecutable")]
    executable: String,
    #[serde(rename = "CFBundlePackageType")]
    package_type: String,
    #[serde(rename = "CFBundleShortVersionString")]
    short_version: String,
}

#[derive(Deserialize)]
struct Provenance {
    version: String,
    platform: String,
    backend: String,
    identity: String,
}

pub(super) fn inspect(
    bundle: &Path,
    id: &str,
    version: &Version,
    installer: Installer,
) -> io::Result<()> {
    let (platform, cpu) = match installer {
        Installer::MacArm64 => ("macos-aarch64", 0x0100_000c_u32),
        Installer::MacX64 => ("macos-x64", 0x0100_0007_u32),
        _ => return Err(invalid("Unexpected macOS installer type")),
    };
    let info: Info = plist::from_bytes(&read_metadata(&bundle.join("Contents/Info.plist"))?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let provenance: Provenance = serde_json::from_slice(&read_metadata(
        &bundle.join("Contents/Resources/BUILD-INFO.json"),
    )?)?;
    let core_version = format!("{}.{}.{}", version.major, version.minor, version.patch);
    if info.id != id
        || info.executable != "clippy-app"
        || info.package_type != "APPL"
        || info.short_version != core_version
        || provenance.identity != id
        || provenance.backend != "slint"
        || provenance.platform != platform
        || provenance.version != version.to_string()
    {
        return Err(invalid("The bundle metadata does not match the release"));
    }

    let executable = bundle.join(EXECUTABLE);
    let metadata = executable.symlink_metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(invalid("The bundle does not contain the executable"));
    }
    let mut header = [0; 16];
    File::open(executable)?.read_exact(&mut header)?;
    // 发行包是单架构的 64 位 Mach-O，前十六字节包含 magic、CPU 和文件类型。
    if header[..4] != 0xfeed_facf_u32.to_le_bytes()
        || header[4..8] != cpu.to_le_bytes()
        || header[12..16] != 2_u32.to_le_bytes()
    {
        return Err(invalid(
            "The executable architecture does not match the release",
        ));
    }
    Ok(())
}

fn read_metadata(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(invalid("The bundle metadata is too large"));
    }
    Ok(bytes)
}

pub(super) fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use tar::{Builder, EntryType, Header};

    fn archive(entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(name, kind, bytes) in entries {
            let mut header = Header::new_ustar();
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(bytes.len() as u64);
            header.set_entry_type(kind);
            header.set_mode(0o6755);
            header.set_cksum();
            tar.append(&header, bytes).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn expands_bundle_files_without_copying_privileged_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let package = archive(&[
            ("Clippy.app/", EntryType::Directory, b""),
            (
                "Clippy.app/Contents/MacOS/clippy-app",
                EntryType::Regular,
                b"executable",
            ),
        ]);
        unpack(&*package, directory.path(), MAX_EXPANDED_BYTES).unwrap();
        let executable = directory.path().join(NAME).join(EXECUTABLE);
        assert_eq!(fs::read(&executable).unwrap(), b"executable");
        assert_eq!(
            executable.metadata().unwrap().permissions().mode() & 0o7777,
            0o755
        );
    }

    #[test]
    fn rejects_outside_files_and_links_instead_of_following_them() {
        let directory = tempfile::tempdir().unwrap();
        for (name, kind) in [
            ("Clippy.app/Contents/../../escape", EntryType::Regular),
            ("/Clippy.app/Contents/absolute", EntryType::Regular),
            ("other.app/Contents/file", EntryType::Regular),
            ("Clippy.app/Contents/link", EntryType::Symlink),
            ("Clippy.app/Contents/link", EntryType::Link),
        ] {
            let package = archive(&[(name, kind, b"")]);
            assert_eq!(
                unpack(&*package, directory.path(), MAX_EXPANDED_BYTES)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData,
                "{name}"
            );
        }
        assert_eq!(directory.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn rejects_truncated_gzip_and_bounds_total_expansion() {
        let directory = tempfile::tempdir().unwrap();
        let package = archive(&[("Clippy.app/Contents/large", EntryType::Regular, &[1; 2048])]);
        assert!(unpack(&*package, directory.path(), 1024).is_err());
        let second = tempfile::tempdir().unwrap();
        assert!(unpack(
            &package[..package.len() - 3],
            second.path(),
            MAX_EXPANDED_BYTES
        )
        .is_err());
    }

    #[test]
    fn matches_the_release_provenance_and_actual_macho_cpu() {
        let directory = tempfile::tempdir().unwrap();
        let bundle = directory.path().join(NAME);
        let main = bundle.join(EXECUTABLE);
        fs::create_dir_all(main.parent().unwrap()).unwrap();
        let resources = bundle.join("Contents/Resources");
        fs::create_dir(&resources).unwrap();
        let id = "com.clippy.desktop";
        let plist = plist::Value::Dictionary(
            [
                ("CFBundleIdentifier", id),
                ("CFBundleExecutable", "clippy-app"),
                ("CFBundlePackageType", "APPL"),
                ("CFBundleShortVersionString", "0.2.1"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), plist::Value::String(value.to_owned())))
            .collect(),
        );
        plist
            .to_file_xml(bundle.join("Contents/Info.plist"))
            .unwrap();
        let version = Version::parse("0.2.1+build.1").unwrap();
        let write_provenance = |platform: &str| {
            fs::write(
                resources.join("BUILD-INFO.json"),
                serde_json::to_vec(&serde_json::json!({
                    "version": version.to_string(),
                    "backend": "slint",
                    "identity": id,
                    "platform": platform,
                }))
                .unwrap(),
            )
            .unwrap();
        };
        write_provenance("macos-aarch64");
        let mut header = [0; 16];
        header[..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
        header[4..8].copy_from_slice(&0x0100_000c_u32.to_le_bytes());
        header[12..16].copy_from_slice(&2_u32.to_le_bytes());
        fs::write(&main, header).unwrap();
        fs::set_permissions(&main, Permissions::from_mode(0o755)).unwrap();

        inspect(&bundle, id, &version, Installer::MacArm64).unwrap();
        assert!(inspect(&bundle, id, &Version::new(0, 2, 1), Installer::MacArm64).is_err());
        assert!(inspect(
            &bundle,
            "com.clippy.qa.slint",
            &version,
            Installer::MacArm64
        )
        .is_err());
        write_provenance("macos-x64");
        assert!(inspect(&bundle, id, &version, Installer::MacX64).is_err());
        header[4..8].copy_from_slice(&0x0100_0007_u32.to_le_bytes());
        fs::write(&main, header).unwrap();
        inspect(&bundle, id, &version, Installer::MacX64).unwrap();
    }

    #[test]
    fn rechecks_the_signature_of_the_archive_used_to_install() {
        use base64::{engine::general_purpose::STANDARD, Engine};

        const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDIxNDdGOEVFNTVEN0EyODUKUldTRm90ZFY3dmhISWZQVlBSd2hlZ2R2MjJ5RGxXS2owN3l6Y1Q5YXZmaUhYL0toeWdOdDRRQ04K";
        const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNhcmdvLXBhY2thZ2VyIHNlY3JldCBrZXkKUlVTRm90ZFY3dmhISVZZMjFVWHdiN3ZnZEV1M25hYkorMmVaV0RpWGhMUGJNOXBSUjl1VjlrUWlYUWVhNzU3UEt3ck9OQWt1cVcrTS80dzU1MjFSU1IxT1ErUTFwR1l3a1FBPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2MDQ3NDAwCWZpbGU6bWFjLWZpeHR1cmUuYXBwLnRhci5negpQT2dYWU5QM21mSWI4Uy80bzFXM2ltRHdOZHR4NWkyeTU3aUZ5YUREQ21ERTlGbDAxSjU4MWt5ZklqdTlPcjlZelhmYkdzTVdrN3hjL2lOR3lHNVlEUT09Cg==";
        const ARCHIVE: &str = "H4sIAAAAAAAC/+3NzQkCMRiE4ZytYitwo8S1gO1AK4jrpwYkCfkR7d7oRfAqiOD7XGaYy4xnF+NtbmPsx+CL+JL7jeRQ0yS5jynsRH1KN4Mxz2zeU+vl+tUf+8KsBqM6rb6g5mJTu1f/aeuOXvadTdPJXaQ7uGupSWYKAAAAAAAAAAAAAAAAAPDb7r8Om1QAKAAA";
        let key = crate::decode_envelope(KEY, PublicKey::decode).unwrap();
        let signature = crate::decode_envelope(SIGNATURE, Signature::decode).unwrap();
        let source = STANDARD.decode(ARCHIVE).unwrap();
        let directory = tempfile::tempdir().unwrap();
        unpack_signed(&*source, directory.path(), &key, &signature).unwrap();
        let resource = directory.path().join("Clippy.app/Contents/Resources/probe");
        assert_eq!(fs::read(resource).unwrap(), b"Signed archive fixture\n");

        let directory = tempfile::tempdir().unwrap();
        let changed = archive(&[(
            "Clippy.app/Contents/Resources/probe",
            EntryType::Regular,
            b"Different bytes",
        )]);
        assert!(matches!(
            unpack_signed(&*changed, directory.path(), &key, &signature),
            Err(Error::Signature)
        ));
    }
}
