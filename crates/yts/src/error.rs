//! The crate's error type.

/// Convenient `Result` alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Anything that can go wrong talking to the YTS API.
///
/// A malformed *individual field* is not an error — those degrade to defaults
/// (lenient deserialization). This type surfaces transport failures, bodies
/// that aren't valid JSON, and YTS replying with a non-`ok` status.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The HTTP request itself failed — DNS, TLS, timeout, or a non-success
    /// status code.
    #[error("YTS request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// The response body could not be decoded as the expected JSON shape.
    #[error("could not decode YTS response: {0}")]
    Decode(#[from] serde_json::Error),

    /// YTS returned a JSON envelope whose `status` was not `"ok"`.
    #[error("YTS returned status {status:?}: {message}")]
    Api { status: String, message: String },
}
