use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    /// The call needs a signed-in account and there is none.
    #[error("not signed in to YouTube Music")]
    NotSignedIn,
    /// Cookies were rejected or could not be parsed.
    #[error("auth: {0}")]
    Auth(String),
    #[error("not found: {0}")]
    NotFound(String),
    /// YouTube answered with an HTTP error.
    #[error("YouTube returned HTTP {status}: {message}")]
    Http { status: u16, message: String },
    /// The response did not look like what we parse.
    #[error("unexpected response: {0}")]
    Parse(String),
    #[error(transparent)]
    Network(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    /// Whether trying again later may work: no network, a rate limit or a server error.
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Network(_) => true,
            Error::Http { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Parse(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_server_and_rate_limit_errors_are_transient() {
        let http = |status| Error::Http { status, message: String::new() };
        assert!(http(503).is_transient());
        assert!(http(429).is_transient());
        assert!(!http(403).is_transient());
        assert!(!Error::NotSignedIn.is_transient());
        assert!(!Error::Auth("stale".into()).is_transient());
    }
}
