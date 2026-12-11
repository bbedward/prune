//! `latest.json`, which `scripts/sign-release.sh` writes for every release, and what its
//! signatures say.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub commit: Option<String>,
    /// By the release file's name.
    pub assets: BTreeMap<String, Asset>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    /// Lowercase hex.
    pub sha256: String,
    /// The release key's Ed25519 signature of `statement(version, name, sha256)`, base64.
    pub signature: String,
}

/// What the release key signs for each file: its version, name and hash together, so that a
/// signature can't vouch for an older file passed off as a newer version, or for another
/// system's file.
pub fn statement(version: &str, asset: &str, sha256: &str) -> String {
    format!(
        "prune-update\n{version}\n{asset}\n{}",
        sha256.to_ascii_lowercase()
    )
}

/// Whether `signature` is `key`'s (raw 32-byte Ed25519) over `message`.
pub fn verify_signature(message: &[u8], signature: &[u8], key: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(message, signature)
        .is_ok()
}

/// Whether `version` comes after `current`, comparing their numbers from the left. Anything after
/// a `-` or `+` (`0.1.40-dev`, `0.1.40+abc`) is left out.
pub fn is_newer(version: &str, current: &str) -> bool {
    let numbers = |text: &str| -> Option<Vec<u64>> {
        let core = text
            .trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()?;
        core.split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect()
    };
    let (Some(theirs), Some(ours)) = (numbers(version), numbers(current)) else {
        return false;
    };
    for index in 0..theirs.len().max(ours.len()) {
        let (left, right) = (
            theirs.get(index).copied().unwrap_or(0),
            ours.get(index).copied().unwrap_or(0),
        );
        if left != right {
            return left > right;
        }
    }
    false
}
