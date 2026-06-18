//! The crate's error type.

/// Convenient `Result` alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Anything that can go wrong scraping 1337x.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The HTTP request itself failed — DNS, TLS, timeout, or a non-success
    /// status code other than a Cloudflare challenge.
    #[error("1337x request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// 1337x (or its mirror) served a Cloudflare interstitial instead of the
    /// page. A plain HTTP client can't pass this — use a network/IP Cloudflare
    /// doesn't challenge, or route through a solver. **Common in practice.**
    #[error("blocked by a Cloudflare challenge at {host}")]
    CloudflareChallenge { host: String },

    /// The page loaded but the expected content (a results table, or a magnet
    /// link on a detail page) wasn't found — usually a layout change.
    #[error("could not parse 1337x page: {0}")]
    Parse(String),
}
