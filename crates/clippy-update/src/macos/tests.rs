use super::*;
use crate::{verify_to_disk, Asset, Release};
use std::{collections::HashMap, ops::ControlFlow};

const ID: &str = "com.clippy.desktop";
const READY_PROBE: &str = r#"
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    const char *version = getenv("CLIPPY_MACOS_UPDATE_READY_VERSION");
    const char *directory = getenv("CLIPPY_MACOS_UPDATE_READY_DIR");
    const char *restored = getenv("CLIPPY_MACOS_UPDATE_RESTORED");
    if (argc != 2 || strcmp(argv[1], "--open") != 0 || !directory ||
        !version || strcmp(version, VERSION) != 0 || !restored)
        return 20;
    if (MODE == 1)
        return 43;
    if (MODE == 2) {
        sleep(60);
        return 44;
    }
    if (strcmp(restored, IS_OLD) != 0)
        return 21;
    char receipt[4096];
    int size = snprintf(receipt, sizeof(receipt), "%s/%s", directory,
                        restored[0] == '1' ? "restored-ready" : "ready");
    if (size < 0 || size >= (int)sizeof(receipt))
        return 22;
    int fd = open(receipt, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0)
        return 23;
    close(fd);
    printf("CLIPPY_FIXTURE_READY version=%s restored=%s\n", version, restored);
    fflush(stdout);
    sleep(2);
    return 0;
}
"#;

fn checked(command: &mut Command) {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}: {}",
        command.get_program().to_string_lossy(),
        String::from_utf8_lossy(&result.stderr),
    );
}

struct Signer {
    private_key: PathBuf,
    public_key: PublicKey,
}

impl Signer {
    fn new(parent: &Path) -> Self {
        let private_key = parent.join("fixture.key");
        checked(
            Command::new("cargo-packager")
                .args(["signer", "generate", "--ci", "--path"])
                .arg(&private_key)
                .args(["--password", "clippy-update-fixture"]),
        );
        let public = fs::read_to_string(parent.join("fixture.key.pub")).unwrap();
        let public_key = decode_envelope(&public, PublicKey::decode).unwrap();
        Self {
            private_key,
            public_key,
        }
    }

    fn package(&self, bundle: &Path, staging: &Path, version: &Version) -> VerifiedInstaller {
        let file_name = HOST_INSTALLER.file_name(version);
        let archive = staging.join(&file_name);
        checked(
            Command::new("/usr/bin/tar")
                .env("COPYFILE_DISABLE", "1")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(bundle.parent().unwrap())
                .arg(NAME),
        );
        checked(
            Command::new("cargo-packager")
                .args(["signer", "sign", "--private-key"])
                .arg(&self.private_key)
                .args(["--password", "clippy-update-fixture"])
                .arg(&archive),
        );
        let signature = fs::read_to_string(staging.join(format!("{file_name}.sig"))).unwrap();
        let release_root = "https://github.com/example/Clippy/releases";
        let release = Release {
            version: version.clone(),
            notes: String::new(),
            platforms: HashMap::from([(
                HOST_INSTALLER.asset().0.to_owned(),
                Asset {
                    url: format!("{release_root}/download/v{version}/{file_name}"),
                    signature,
                },
            )]),
        };
        let offer = release.offer_at(HOST_INSTALLER, release_root).unwrap();
        let source = File::open(&archive).unwrap();
        let length = source.metadata().unwrap().len();
        verify_to_disk(
            &offer,
            &self.public_key,
            staging,
            source,
            Some(length),
            |_, _| ControlFlow::Continue(()),
        )
        .unwrap()
    }
}

fn make_bundle(app: &Path, version: &Version, is_old: bool, mode: u8) {
    let executable = app.join(EXECUTABLE);
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    let resources = app.join("Contents/Resources");
    fs::create_dir(&resources).unwrap();
    let info = serde_json::json!({
        "CFBundleIdentifier": ID,
        "CFBundleExecutable": "clippy-app",
        "CFBundleName": "Clippy",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version.to_string(),
        "CFBundleVersion": version.to_string(),
    });
    plist::to_file_xml(app.join("Contents/Info.plist"), &info).unwrap();
    let platform = if HOST_INSTALLER == Installer::MacArm64 {
        "macos-aarch64"
    } else {
        "macos-x64"
    };
    fs::write(
        resources.join("BUILD-INFO.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": version.to_string(),
            "backend": "slint",
            "identity": ID,
            "platform": platform,
        }))
        .unwrap(),
    )
    .unwrap();
    let test_source = app.parent().unwrap().join("probe.c");
    fs::write(&test_source, READY_PROBE).unwrap();
    checked(
        Command::new("/usr/bin/clang")
            .arg(format!("-DVERSION=\"{version}\""))
            .arg(format!("-DMODE={mode}"))
            .arg(if is_old {
                "-DIS_OLD=\"1\""
            } else {
                "-DIS_OLD=\"0\""
            })
            .arg(&test_source)
            .arg("-o")
            .arg(&executable),
    );
    checked(
        Command::new("/usr/bin/codesign")
            .args([
                "--force",
                "--sign",
                "-",
                "--options",
                "runtime",
                "--timestamp=none",
            ])
            .arg(app),
    );
    verify_code_signature(app).unwrap();
}

struct TestCase {
    installation: PathBuf,
    data: PathBuf,
    input: PathBuf,
    existing: CurrentMacApp,
    candidate: PathBuf,
    version: Version,
}

impl TestCase {
    fn new(parent: &Path, name: &str, new_mode: u8) -> Self {
        let parent = parent.join(name);
        let installation = parent.join("Applications for Update Test");
        let input = parent.join("Release Package");
        let data = parent.join("User Data");
        for directory in [&installation, &input, &data] {
            fs::create_dir_all(directory).unwrap();
        }
        fs::write(data.join("history.txt"), b"previous history").unwrap();
        let app = installation.join("Clippy Installed.app");
        let old_version = Version::new(0, 2, 0);
        let version = Version::new(0, 2, 1);
        make_bundle(&app, &old_version, true, 0);
        let candidate = input.join(NAME);
        make_bundle(&candidate, &version, false, new_mode);
        let existing = CurrentMacApp::identify(&app.join(EXECUTABLE), ID, old_version).unwrap();
        Self {
            installation,
            data,
            input,
            existing,
            candidate,
            version,
        }
    }

    fn installed(&self, expected: &Version) {
        let current = &self.existing.path;
        bundle::inspect(current, ID, expected, HOST_INSTALLER).unwrap();
        verify_code_signature(current).unwrap();
        assert_eq!(
            fs::read(self.data.join("history.txt")).unwrap(),
            b"previous history"
        );
        assert!(
            self.installation.read_dir().unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .as_bytes()
                .starts_with(TRANSACTION_PREFIX.as_bytes())),
            "transaction staging was not cleaned"
        );
    }
}

#[test]
#[ignore = "requires the pinned cargo-packager signer on both native macOS QA runners"]
fn installed_app_update_and_rollback() {
    let directory = TempDir::new().unwrap();
    let signer = Signer::new(directory.path());
    let timeout = Duration::from_secs(3);

    for (name, mode) in [("success", 0), ("early exit", 1), ("timeout", 2)] {
        let test = TestCase::new(directory.path(), name, mode);
        let package = signer.package(&test.candidate, &test.input, &test.version);
        let prepared = test
            .existing
            .prepare_with_key(&package, &test.data, &signer.public_key)
            .unwrap();
        let concurrent = File::open(test.data.join(LAUNCH_LOCK)).unwrap();
        assert!(matches!(
            concurrent.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        let result = prepared.install_with_timeout(timeout).unwrap();
        let old_version = &test.existing.version;
        match (mode, result) {
            (0, InstallOutcome::Updated) => test.installed(&test.version),
            (1, InstallOutcome::PreviousVersion(StartError::Exited(status))) => {
                assert_eq!(status.code(), Some(43));
                test.installed(old_version);
            }
            (2, InstallOutcome::PreviousVersion(StartError::Timeout)) => {
                test.installed(old_version)
            }
            _ => panic!("unexpected result for {name}"),
        }
        println!("PASS macOS application exchange {name}");
    }

    let test = TestCase::new(directory.path(), "wrong version and denied", 0);
    let advertised = Version::new(0, 2, 2);
    let wrong = signer.package(&test.candidate, &test.input, &advertised);
    assert!(matches!(
        test.existing
            .prepare_with_key(&wrong, &test.data, &signer.public_key),
        Err(InstallError::Bundle(_))
    ));
    let package = signer.package(&test.candidate, &test.input, &test.version);
    fs::set_permissions(&test.installation, Permissions::from_mode(0o555)).unwrap();
    let denied = test
        .existing
        .prepare_with_key(&package, &test.data, &signer.public_key);
    fs::set_permissions(&test.installation, Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        denied,
        Err(InstallError::Location(error)) if error.kind() == io::ErrorKind::PermissionDenied
    ));
    test.installed(&test.existing.version);
    println!("PASS macOS signed wrong version and denied destination");

    let test = TestCase::new(directory.path(), "tampered app", 0);
    let package = signer.package(&test.candidate, &test.input, &test.version);
    let added = test.candidate.join("Contents/Resources/altered");
    fs::write(added, b"not present when the bundle was signed").unwrap();
    let modified = signer.package(&test.candidate, &test.input, &test.version);
    fs::copy(modified.path(), package.path()).unwrap();
    assert!(matches!(
        test.existing
            .prepare_with_key(&package, &test.data, &signer.public_key),
        Err(InstallError::Archive(Error::Signature))
    ));
    assert!(matches!(
        test.existing
            .prepare_with_key(&modified, &test.data, &signer.public_key),
        Err(InstallError::Bundle(_))
    ));
    test.installed(&test.existing.version);
    println!("PASS macOS modified archive and modified code signature");
}
