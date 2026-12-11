//! TLS for the HTTP source: native-tls (Security.framework, SChannel, OpenSSL) everywhere but
//! Android, where native-tls means OpenSSL, which the NDK doesn't have. There it's rustls (ring)
//! trusting the system's CA store.

use std::sync::Arc;
use ureq::AgentBuilder;

#[cfg(not(target_os = "android"))]
pub(crate) fn with_tls(agent: AgentBuilder) -> AgentBuilder {
    match ureq::native_tls::TlsConnector::new() {
        Ok(tls) => agent.tls_connector(Arc::new(tls)),
        Err(e) => {
            tracing::error!("no TLS available, https streams will fail: {e}");
            agent
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) fn with_tls(agent: AgentBuilder) -> AgentBuilder {
    agent.tls_connector(Arc::new(android::Rustls::new()))
}

#[cfg(target_os = "android")]
mod android {
    use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, ServerName};
    use std::io::{self, Read, Write};
    use std::net::TcpStream;
    use std::sync::{Arc, OnceLock};
    use ureq::ReadWrite;

    /// Android's CA store: the updatable one (Android 14+), then the system image's.
    const CA_DIRS: [&str; 2] = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"];

    fn roots() -> RootCertStore {
        let mut roots = RootCertStore::empty();
        for dir in CA_DIRS {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for path in entries.flatten().map(|e| e.path()) {
                if let Some(Ok(cert)) = CertificateDer::pem_file_iter(&path).ok().and_then(|mut certs| certs.next()) {
                    let _ = roots.add(cert);
                }
            }
            if !roots.is_empty() {
                break;
            }
        }
        if roots.is_empty() {
            tracing::error!("no CA certificates found, https streams will fail");
        }
        roots
    }

    pub(super) struct Rustls(OnceLock<Arc<ClientConfig>>);

    impl Rustls {
        pub(super) fn new() -> Self {
            Self(OnceLock::new())
        }

        /// Built on first use: reading the CA store takes a moment.
        fn config(&self) -> Arc<ClientConfig> {
            self.0
                .get_or_init(|| {
                    // aws-lc-rs, the post-quantum one, carries the OpenSSL license; ring is ISC/Apache.
                    #[allow(deprecated, reason = "ring has no post-quantum key exchange")]
                    let provider = Arc::new(rustls::crypto::ring::default_provider());
                    let config = ClientConfig::builder_with_provider(provider)
                        .with_safe_default_protocol_versions()
                        .expect("ring supports the default TLS versions")
                        .with_root_certificates(roots())
                        .with_no_client_auth();
                    Arc::new(config)
                })
                .clone()
        }
    }

    impl ureq::TlsConnector for Rustls {
        fn connect(&self, dns_name: &str, io: Box<dyn ReadWrite>) -> Result<Box<dyn ReadWrite>, ureq::Error> {
            let invalid = |e: String| ureq::Error::from(io::Error::new(io::ErrorKind::InvalidInput, e));
            let name = ServerName::try_from(dns_name.to_owned()).map_err(|e| invalid(e.to_string()))?;
            let conn = ClientConnection::new(self.config(), name).map_err(|e| invalid(e.to_string()))?;
            Ok(Box::new(TlsStream(StreamOwned::new(conn, io))))
        }
    }

    struct TlsStream(StreamOwned<ClientConnection, Box<dyn ReadWrite>>);

    impl Read for TlsStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for TlsStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    impl std::fmt::Debug for TlsStream {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_tuple("TlsStream").field(self.0.get_ref()).finish()
        }
    }

    impl ReadWrite for TlsStream {
        fn socket(&self) -> Option<&TcpStream> {
            self.0.get_ref().socket()
        }
    }
}
