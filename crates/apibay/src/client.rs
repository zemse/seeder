//! The async HTTP client.

use crate::{Result, Torrent};

/// apibay's canonical base URL.
pub const DEFAULT_BASE_URL: &str = "https://apibay.org";

/// An async client for the apibay JSON API.
///
/// Cheap to clone — it wraps a [`reqwest::Client`], which is itself an `Arc`
/// internally. Point it at [`DEFAULT_BASE_URL`] with [`Client::new`], or at a
/// mirror / proxy / mock server with [`Client::with_base_url`].
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: String,
}

impl Client {
    /// A client targeting the default apibay base URL ([`DEFAULT_BASE_URL`]).
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    /// A client targeting `base_url` — a mirror, a reverse proxy, or a mock
    /// server in tests. A trailing slash is fine; it's trimmed.
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self::with_http_client(reqwest::Client::new(), base_url)
    }

    /// A client over a caller-supplied [`reqwest::Client`] — use this to set
    /// timeouts, a proxy, or a custom user-agent — pointed at `base_url`.
    pub fn with_http_client(http: reqwest::Client, base_url: impl Into<String>) -> Self {
        let mut base_url = base_url.into();
        while base_url.ends_with('/') {
            base_url.pop();
        }
        Self { http, base_url }
    }

    /// The base URL this client targets.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Search every category. Returns the matching torrents (the "no results"
    /// sentinel row is filtered out, so an empty search yields an empty `Vec`).
    pub async fn search(&self, query: &str) -> Result<Vec<Torrent>> {
        self.search_in_category(query, 0).await
    }

    /// Search within a category code (`0` = all categories). Category codes map
    /// to labels via [`category_label`](crate::category_label) — e.g. `303` is
    /// "Applications > UNIX".
    pub async fn search_in_category(&self, query: &str, category: u64) -> Result<Vec<Torrent>> {
        let cat = category.to_string();
        let body = self
            .http
            .get(format!("{}/q.php", self.base_url))
            .query(&[("q", query), ("cat", cat.as_str())])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let list: Vec<Torrent> = serde_json::from_str(&body)?;
        Ok(list
            .into_iter()
            .filter(|t| !t.is_empty_sentinel())
            .collect())
    }

    /// Fetch full details for one torrent id (apibay's `t.php`), including the
    /// long description.
    pub async fn details(&self, id: u64) -> Result<Torrent> {
        let body = self
            .http
            .get(format!("{}/t.php", self.base_url))
            .query(&[("id", id.to_string())])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Ok(serde_json::from_str(&body)?)
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_trailing_slashes_from_base_url() {
        assert_eq!(
            Client::with_base_url("https://x.test/").base_url(),
            "https://x.test"
        );
        assert_eq!(
            Client::with_base_url("https://x.test///").base_url(),
            "https://x.test"
        );
        assert_eq!(Client::new().base_url(), DEFAULT_BASE_URL);
    }
}
