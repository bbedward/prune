//! Lookup and parse errors. "No lyrics" is not an error: see [`Error::is_not_found`].

/// Errors from the parsers, providers and [`crate::Client`].
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Error {
    /// A provider's request budget is spent (burst of 10, then one every 2 seconds).
    #[error("rate limited")]
    RateLimited,
    /// Over [`crate::MAX_SOURCE_BYTES`], [`crate::MAX_LINES`] or [`crate::MAX_WORDS`].
    #[error("lyrics too large")]
    TooLarge,
    #[error("lyrics are not valid utf-8")]
    Encoding,
    /// The provider has no lyrics for the track. Cached as a miss.
    #[error("lyrics not found")]
    NotFound,
    /// BetterLyrics' 401: its server has not cached the track yet. A miss that is not cached.
    #[error("lyrics not found: not cached by provider")]
    Uncached,
    /// Sync claimed but every stamp is zero (LyricsPlus does this for some Apple tracks).
    #[error("lyrics not found: synced lyrics without timing")]
    UntimedSync,
    /// A non-2xx provider response that is not a plain "no such track".
    #[error("HTTP {0}")]
    Status(u16),
    #[error("unknown lyrics provider: {0}")]
    UnknownProvider(String),
    #[error("invalid timed lyrics document")]
    Ttml,
    #[error("invalid Lyricsfile document")]
    Lyricsfile,
    #[error("invalid krc document")]
    Krc,
    #[error("lyric timestamp overflow")]
    Overflow,
    #[error("xml: {0}")]
    Xml(String),
    #[error("yaml: {0}")]
    Yaml(String),
    #[error("invalid lyrics response: {0}")]
    InvalidResponse(String),
    #[error("unknown lyrics format {0:?}")]
    UnknownFormat(String),
    #[error("{0}")]
    Http(String),
    /// A deadline passed: the lookup's 12 seconds, a request's own timeout, or a command's.
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Command(String),
    #[error("lyrics: a choice needs a cache dir and a track with artist and title")]
    NoChoicePath,
}

impl Error {
    /// Mirrors Go's `errors.Is(err, errNotFound)`: a definite miss rather than a failure.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::NotFound | Error::Uncached | Error::UntimedSync)
    }

    /// A deadline passed (Go's `context.DeadlineExceeded`).
    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Timeout(_))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}
