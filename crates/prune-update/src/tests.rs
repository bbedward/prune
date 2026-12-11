use std::path::{Path, PathBuf};

use base64::Engine as _;
use ring::signature::KeyPair as _;

use super::*;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[test]
fn takes_only_what_the_release_key_signed() {
    // Signed with the real release key by `openssl pkeyutl -sign -rawin`, as the release
    // workflow signs, over the statement of a made-up file.
    let sha = "2ca8fc2218ddba106348c483d3ce4835fbe6ef77cf0332048bf035fc11b9f4e8";
    let signature = B64
        .decode("9WjWRoi170xbpAL8bSpXrVLu/H7qyMZz3wxioBtkvron6gBrYxnxCVSsKbVtPgrHdlQXANSuT5sHGJ8Wj9/xAg==")
        .unwrap();
    let key = B64.decode(PUBLIC_KEY).unwrap();
    let message = statement("0.1.1", "Prune-linux-x86_64.AppImage", sha);
    assert!(verify_signature(message.as_bytes(), &signature, &key));

    // Another version, another file, another hash or a changed signature: refused.
    for other in [
        statement("0.1.2", "Prune-linux-x86_64.AppImage", sha),
        statement("0.1.1", "Prune-linux-aarch64.AppImage", sha),
        statement(
            "0.1.1",
            "Prune-linux-x86_64.AppImage",
            &sha.replace('2', "3"),
        ),
    ] {
        assert!(!verify_signature(other.as_bytes(), &signature, &key));
    }
    let mut forged = signature.clone();
    forged[10] ^= 1;
    assert!(!verify_signature(message.as_bytes(), &forged, &key));
    assert!(!verify_signature(message.as_bytes(), &signature, &[0; 32]));
    assert!(!verify_signature(message.as_bytes(), &[], &key));
}

#[test]
fn the_statement_is_what_the_release_workflow_signs() {
    assert_eq!(
        statement("0.1.40", "Prune-macos-arm64.zip", "ABCDEF"),
        "prune-update\n0.1.40\nPrune-macos-arm64.zip\nabcdef"
    );
}

#[test]
fn compares_versions() {
    assert!(is_newer("0.1.10", "0.1.9"));
    assert!(is_newer("0.2.0", "0.1.99"));
    assert!(is_newer("1.0.0", "0.9"));
    assert!(is_newer("v0.1.41", "0.1.40"));
    assert!(is_newer("0.1.41", "0.1.40-dev"));
    assert!(!is_newer("0.1.40", "0.1.40"));
    assert!(!is_newer("1.0", "1.0.0"));
    assert!(!is_newer("0.1.99", "0.2.0"));
    assert!(!is_newer("0.1.40+abc", "0.1.40"));
    assert!(!is_newer("", "0.1.0"));
    assert!(!is_newer("latest", "0.1.0"));
}

#[test]
fn reads_the_manifest() {
    let manifest: Manifest = serde_json::from_str(
        r#"{"version":"0.1.40","commit":"abc1234","assets":{"Prune-macos-arm64.zip":{"sha256":"00","signature":"AA=="}}}"#,
    )
    .unwrap();
    assert_eq!(manifest.version, "0.1.40");
    assert_eq!(manifest.commit.as_deref(), Some("abc1234"));
    assert_eq!(manifest.assets["Prune-macos-arm64.zip"].sha256, "00");
}

#[test]
fn every_release_file_has_a_name_that_never_changes() {
    let names = [
        "Prune-macos-arm64.zip",
        "Prune-macos-x86_64.zip",
        "Prune-linux-x86_64.AppImage",
        "Prune-linux-aarch64.AppImage",
        "Prune-windows-x86_64.zip",
    ];
    if let Some(name) = default_asset_name() {
        assert!(names.contains(&name), "{name}");
    }
}

/// A release in a folder, signed with a key made for the test.
struct Release {
    dir: PathBuf,
    key: ring::signature::Ed25519KeyPair,
}

impl Release {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("prune-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("release")).unwrap();
        let pkcs8 =
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .unwrap();
        let key = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        Self { dir, key }
    }

    fn public_key(&self) -> String {
        B64.encode(self.key.public_key().as_ref())
    }

    /// Publishes `bytes` as this system's file of `version`, with its manifest.
    fn publish(&self, version: &str, bytes: &[u8]) {
        let asset = default_asset_name().unwrap();
        std::fs::write(self.dir.join("release").join(asset), bytes).unwrap();
        let sha = hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        let signature = B64.encode(
            self.key
                .sign(statement(version, asset, &sha).as_bytes())
                .as_ref(),
        );
        let manifest = Manifest {
            version: version.into(),
            commit: None,
            assets: [(
                asset.to_string(),
                Asset {
                    sha256: sha,
                    signature,
                },
            )]
            .into(),
        };
        std::fs::write(
            self.dir.join("release").join(MANIFEST),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn updater(&self, current: &str, key: &str, target: &Path) -> Updater {
        let config = UpdateConfig {
            repo: REPO.into(),
            current_version: current.into(),
            public_key: key.into(),
            asset_name: default_asset_name().unwrap().into(),
        };
        Updater::new(config)
            .with_releases(&format!("file://{}", self.dir.join("release").display()))
            .with_target(target.to_path_buf())
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What a release file of this system holds, with `marker` inside, and the copy it replaces.
#[cfg(target_os = "macos")]
fn copy_of_prune(dir: &Path, marker: &str) -> (Vec<u8>, PathBuf) {
    let app = dir.join(format!("build-{marker}/Prune.app"));
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(app.join("Contents/MacOS/prune"), marker).unwrap();
    let zip = dir.join(format!("{marker}.zip"));
    let status = std::process::Command::new("ditto")
        .args(["-c", "-k", "--keepParent"])
        .arg(&app)
        .arg(&zip)
        .status()
        .unwrap();
    assert!(status.success());
    (
        std::fs::read(zip).unwrap(),
        dir.join("Applications/Prune.app"),
    )
}

#[cfg(target_os = "macos")]
fn installed(target: &Path) -> String {
    std::fs::read_to_string(target.join("Contents/MacOS/prune")).unwrap()
}

#[cfg(target_os = "linux")]
fn copy_of_prune(dir: &Path, marker: &str) -> (Vec<u8>, PathBuf) {
    (
        marker.as_bytes().to_vec(),
        dir.join("Applications/prune.AppImage"),
    )
}

#[cfg(target_os = "linux")]
fn installed(target: &Path) -> String {
    std::fs::read_to_string(target).unwrap()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn install_old(dir: &Path, target: &Path) {
    let (old, _) = copy_of_prune(dir, "old");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    if cfg!(target_os = "macos") {
        std::fs::rename(dir.join("build-old/Prune.app"), target).unwrap();
    } else {
        std::fs::write(target, old).unwrap();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn finds_downloads_verifies_and_installs_a_newer_release() {
    let release = Release::new("install");
    let (new, target) = copy_of_prune(&release.dir, "new");
    install_old(&release.dir, &target);
    release.publish("0.1.41", &new);

    let updater = release.updater("0.1.40", &release.public_key(), &target);
    let update = updater.check().unwrap().expect("0.1.41 is newer");
    assert_eq!(update.version, "0.1.41");
    let mut fractions = Vec::new();
    let staged = updater
        .download(&update, |fraction| fractions.push(fraction))
        .unwrap();
    assert_eq!(fractions.last().copied(), Some(1.0));
    assert_eq!(installed(&target), "old");
    install::replace(&staged).unwrap();
    assert_eq!(installed(&target), "new");
    let leftovers = std::fs::read_dir(target.parent().unwrap()).unwrap().count();
    assert_eq!(leftovers, 1, "the staging folder is gone");

    // The same version again, or an older one, is no update.
    assert_eq!(
        release
            .updater("0.1.41", &release.public_key(), &target)
            .check()
            .unwrap(),
        None
    );
    assert_eq!(
        release
            .updater("0.2.0", &release.public_key(), &target)
            .check()
            .unwrap(),
        None
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn refuses_a_download_signed_by_another_key_or_changed() {
    let release = Release::new("refuse");
    let (new, target) = copy_of_prune(&release.dir, "new");
    install_old(&release.dir, &target);
    release.publish("0.1.41", &new);

    let other = Release::new("other");
    let updater = release.updater("0.1.40", &other.public_key(), &target);
    let update = updater.check().unwrap().unwrap();
    assert!(matches!(
        updater.download(&update, |_| {}),
        Err(Error::Signature)
    ));

    // The real release key didn't sign it either.
    let updater = release.updater("0.1.40", PUBLIC_KEY, &target);
    assert!(matches!(
        updater.download(&update, |_| {}),
        Err(Error::Signature)
    ));

    // The file changed after it was signed.
    let asset = default_asset_name().unwrap();
    let mut changed = new.clone();
    changed.push(0);
    std::fs::write(release.dir.join("release").join(asset), changed).unwrap();
    let updater = release.updater("0.1.40", &release.public_key(), &target);
    assert!(matches!(
        updater.download(&update, |_| {}),
        Err(Error::Hash)
    ));

    assert_eq!(installed(&target), "old");
}
