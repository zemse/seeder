//! The crate's error type.

/// Convenient `Result` alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Anything that can go wrong talking to apibay.
///
/// Deliberately small. A malformed *individual field* in an otherwise-valid
/// response is **not** an error — those degrade to defaults (see the crate-level
/// docs on lenient deserialization). This type only surfaces transport failures
/// and a response body that isn't valid JSON of the expected top-level shape.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The HTTP request itself failed — DNS, TLS, timeout, or a non-success
    /// status code.
    #[error("apibay request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// The response body could not be decoded as the expected JSON shape (e.g.
    /// apibay returned an object where an array was expected, or invalid JSON).
    #[error("could not decode apibay response: {0}")]
    Decode(#[from] serde_json::Error),
}
