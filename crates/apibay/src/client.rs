//! The async HTTP client.

use crate::{Result, Torrent, TorrentFile};

/// apibay's canonical base URL.
pub const DEFAULT_BASE_URL: &str = "https://apibay.org";

/// An async client for the apibay JSON API.
///
/// Cheap to clone — it wraps a [`reqwest::Client`], which is itself an `Arc`
/// internally. Point it at [`DEFAULT_BASE_URL`] with [`Client::new`], or at a
/// mirror / proxy / mock server with [`Client::with_base_url`].
///
/// Covers the full surface the website uses: search ([`search`](Self::search)),
/// details ([`details`](Self::details)), the file list ([`files`](Self::files)),
/// the precompiled top-100 lists ([`top100`](Self::top100) /
/// [`top100_recent_page`](Self::top100_recent_page)), and the pagination count
/// ([`count`](Self::count)).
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

    /// GET `<base>/<path>` with `query`, erroring on a non-success status, and
    /// return the raw body.
    async fn get_text(&self, path: &str, query: &[(&str, &str)]) -> Result<String> {
        Ok(self
            .http
            .get(format!("{}/{}", self.base_url, path))
            .query(query)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?)
    }

    /// Search every category. The "no results" sentinel row is filtered out, so
    /// an empty search yields an empty `Vec`.
    ///
    /// `query` is passed through to apibay, which understands a few prefixes:
    /// `category:<code>` (all in a category), `user:<name>` (a user's uploads),
    /// and plain keywords otherwise. See also [`category`](Self::category) and
    /// [`user_uploads`](Self::user_uploads).
    pub async fn search(&self, query: &str) -> Result<Vec<Torrent>> {
        self.search_in_category(query, 0).await
    }

    /// Search within a category code (`0` = all categories). Category codes map
    /// to labels via [`category_label`](crate::category_label).
    pub async fn search_in_category(&self, query: &str, category: u64) -> Result<Vec<Torrent>> {
        let cat = category.to_string();
        let body = self
            .get_text("q.php", &[("q", query), ("cat", &cat)])
            .await?;
        Ok(filter_sentinels(serde_json::from_str(&body)?))
    }

    /// All torrents in a category (`category:<code>` search).
    pub async fn category(&self, code: u64) -> Result<Vec<Torrent>> {
        self.search(&format!("category:{code}")).await
    }

    /// A user's uploads (`user:<name>` search).
    pub async fn user_uploads(&self, username: &str) -> Result<Vec<Torrent>> {
        self.search(&format!("user:{username}")).await
    }

    /// Full details for one torrent id (apibay's `t.php`), including the long
    /// description.
    pub async fn details(&self, id: u64) -> Result<Torrent> {
        let body = self.get_text("t.php", &[("id", &id.to_string())]).await?;
        Ok(serde_json::from_str(&body)?)
    }

    /// The file list for a torrent (apibay's `f.php`). Returns an empty `Vec`
    /// when apibay has no stored file list for the id (its "Filelist not found"
    /// placeholder).
    pub async fn files(&self, id: u64) -> Result<Vec<TorrentFile>> {
        let body = self.get_text("f.php", &[("id", &id.to_string())]).await?;
        let files: Vec<TorrentFile> = serde_json::from_str(&body)?;
        if matches!(files.as_slice(), [f] if f.name == "Filelist not found") {
            return Ok(Vec::new());
        }
        Ok(files)
    }

    /// Top-100 torrents for a category token, served from apibay's precompiled
    /// JSON. Tokens include `"recent"`, a category code like `"300"`, a section
    /// root like `"200"`, `"48h"` (everything in the last 48h), and `"48h_<code>"`.
    pub async fn top100(&self, category: &str) -> Result<Vec<Torrent>> {
        let path = if category == "recent" {
            "precompiled/data_top100_recent.json".to_string()
        } else {
            format!("precompiled/data_top100_{category}.json")
        };
        let body = self.get_text(&path, &[]).await?;
        Ok(filter_sentinels(serde_json::from_str(&body)?))
    }

    /// A page of the recent top-100 list (`page 0` == `top100("recent")`;
    /// higher pages reach further back).
    pub async fn top100_recent_page(&self, page: u32) -> Result<Vec<Torrent>> {
        if page == 0 {
            return self.top100("recent").await;
        }
        let path = format!("precompiled/data_top100_recent_{page}.json");
        let body = self.get_text(&path, &[]).await?;
        Ok(filter_sentinels(serde_json::from_str(&body)?))
    }

    /// The pagination count apibay reports for a `pcnt:` query — e.g.
    /// `count("<username>")` for how many of a user's uploads exist, or
    /// `count("recent")`. apibay returns this as a quoted number.
    pub async fn count(&self, what: &str) -> Result<u64> {
        let q = format!("pcnt:{what}");
        let body = self.get_text("q.php", &[("q", &q)]).await?;
        // The body is a quoted number like `"895"`; fall back to a bare parse.
        Ok(serde_json::from_str::<String>(&body)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .or_else(|| body.trim().trim_matches('"').parse().ok())
            .unwrap_or(0))
    }
}

/// Drop apibay's "no results" sentinel rows from a list.
fn filter_sentinels(list: Vec<Torrent>) -> Vec<Torrent> {
    list.into_iter()
        .filter(|t| !t.is_empty_sentinel())
        .collect()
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
