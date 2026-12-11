//! The HTTP client for the resolver's own requests: InnerTube, `sw.js_data`, URL probes and
//! yt-dlp downloads.
//!
//! On desktops rustls checks certificates against the system's roots (rustls-native-certs). It
//! finds none on iOS and Android, so there iOS uses the system verifier (Security.framework,
//! through rustls-platform-verifier) and Android loads the system CA store itself.

use std::time::Duration;

pub(crate) const USER_AGENT: &str =
    concat!("prune/", env!("CARGO_PKG_VERSION"), " (+https://github.com/bbedward/prune)");

/// A client that verifies TLS on every platform Prune runs on, through `proxy` if set. Use it
/// (or the same setup) to fetch the stream URLs on iOS and Android too.
pub fn http_client(proxy: Option<&str>) -> reqwest::Client {
    let mut b = reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(Duration::from_secs(15));
    b = mobile_tls(b);
    if let Some(p) = proxy.filter(|p| !p.is_empty()) {
        match reqwest::Proxy::all(p) {
            Ok(p) => b = b.proxy(p),
            Err(e) => tracing::warn!("ignoring proxy {p:?}: {e}"),
        }
    }
    b.build().unwrap_or_default()
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn mobile_tls(b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    b
}

#[cfg(target_os = "ios")]
fn mobile_tls(b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    use rustls_platform_verifier::BuilderVerifierExt;
    // Like reqwest: the app's installed provider if there is one, else ring.
    #[allow(deprecated)]
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(rustls::crypto::ring::default_provider()));
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|c| c.with_platform_verifier());
    match config {
        Ok(c) => b.use_preconfigured_tls(c.with_no_client_auth()),
        Err(e) => {
            tracing::warn!("no platform TLS verifier: {e}");
            b
        }
    }
}

/// The system CA store, which is what an Android app trusts by default (apps targeting API 24+
/// ignore user-added CAs). rustls-platform-verifier would also work, but needs JNI setup and its
/// Kotlin component in the app, and panics on first use without them.
#[cfg(target_os = "android")]
fn mobile_tls(mut b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    static ROOTS: std::sync::OnceLock<Vec<reqwest::Certificate>> = std::sync::OnceLock::new();
    let roots = ROOTS.get_or_init(|| {
        // Android 14+ keeps the updatable store in the Conscrypt APEX; earlier versions in /system.
        let roots = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"]
            .iter()
            .map(|d| load_pem_dir(std::path::Path::new(d)))
            .find(|certs| !certs.is_empty())
            .unwrap_or_default();
        tracing::debug!("{} system CA certificates", roots.len());
        roots
    });
    for c in roots {
        b = b.add_root_certificate(c.clone());
    }
    b
}

/// Every certificate in the PEM files of `dir`. Android's files hold one PEM certificate each,
/// with its text dump around it.
#[cfg(any(target_os = "android", test))]
pub(crate) fn load_pem_dir(dir: &std::path::Path) -> Vec<reqwest::Certificate> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|pem| reqwest::Certificate::from_pem_bundle(&pem).ok())
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_style_ca_dir() {
        // ISRG Root X1 as Android ships it: PEM, then the text dump, named by subject hash.
        let dir = tempfile::tempdir().unwrap();
        let cert = include_bytes!("../tests/fixtures/android_cacerts/6187b673.0");
        std::fs::write(dir.path().join("6187b673.0"), cert).unwrap();
        let certs = load_pem_dir(dir.path());
        assert_eq!(certs.len(), 1);
        let client = reqwest::Client::builder().tls_built_in_root_certs(false).add_root_certificate(certs[0].clone());
        assert!(client.build().is_ok());
        assert!(load_pem_dir(&dir.path().join("missing")).is_empty());
    }
}
