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

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Parse(e.to_string())
    }
}
