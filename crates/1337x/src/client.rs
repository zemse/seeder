//! The async HTTP client (scrapes HTML; no JSON API exists for 1337x).

use crate::error::{Error, Result};
use crate::model::{self, SearchResult};

/// The primary 1337x host.
pub const DEFAULT_BASE_URL: &str = "https://1337x.to";

/// Known 1337x hosts. All are usually behind Cloudflare; a caller can try them
/// in turn via [`Client::with_base_url`] when one is blocked.
pub const MIRRORS: &[&str] = &[
    "https://1337x.to",
    "https://1337x.st",
    "https://x1337x.ws",
    "https://x1337x.eu",
];

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

/// An async client for 1337x.
///
/// 1337x has no API — this scrapes the site's HTML and extracts magnet links
/// from each torrent's detail page. **Heads-up:** 1337x sits behind Cloudflare,
/// which challenges plain HTTP clients; when that happens calls return
/// [`Error::CloudflareChallenge`] rather than bad data. It works from networks /
/// IPs Cloudflare doesn't gate (e.g. a residential connection), or behind a
/// challenge solver.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: String,
}

impl Client {
    /// A client targeting the primary host ([`DEFAULT_BASE_URL`]).
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    /// A client targeting `base_url` — pick a [`MIRRORS`] entry, or a proxy.
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self::with_http_client(reqwest::Client::new(), base_url)
    }

    /// A client over a caller-supplied [`reqwest::Client`] (timeouts, proxy,
    /// cookies for a solved Cloudflare clearance) pointed at `base_url`.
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

    /// GET a URL, returning its HTML — or [`Error::CloudflareChallenge`] when
    /// Cloudflare intercepts (a `403`, or a `200` carrying the challenge page).
    async fn get_html(&self, url: &str) -> Result<String> {
        let resp = self
            .http
            .get(url)
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .send()
            .await?;
        let host = resp.url().host_str().unwrap_or_default().to_string();
        if resp.status().as_u16() == 403 {
            return Err(Error::CloudflareChallenge { host });
        }
        let body = resp.error_for_status()?.text().await?;
        if model::looks_like_cloudflare(&body) {
            return Err(Error::CloudflareChallenge { host });
        }
        Ok(body)
    }

    /// Search every category (page 1).
    pub async fn search(&self, query: &str) -> Result<Vec<SearchResult>> {
        self.search_in_category(query, None, 1).await
    }

    /// Search, optionally within a category slug (e.g. `"Movies"`, `"Apps"`,
    /// `"Games"`, `"TV"`, `"Music"`), at a 1-based `page`.
    pub async fn search_in_category(
        &self,
        query: &str,
        category: Option<&str>,
        page: u32,
    ) -> Result<Vec<SearchResult>> {
        let q = encode_segment(query);
        let page = page.max(1);
        let path = match category {
            Some(cat) => format!("category-search/{q}/{cat}/{page}/"),
            None => format!("search/{q}/{page}/"),
        };
        let html = self
            .get_html(&format!("{}/{}", self.base_url, path))
            .await?;
        Ok(model::parse_search_results(&html))
    }

    /// Browse a "Top 100" listing — the site's curated leaderboards, which need
    /// no search term. `category` is a section slug as used in the URL
    /// (`"movies"`, `"television"`, `"games"`, `"music"`, `"applications"`,
    /// `"anime"`, `"documentaries"`, `"other"`, `"xxx"`), or `None` for the
    /// overall Top 100. These pages use the same `table-list` markup as search
    /// results, so [`model::parse_search_results`] handles them too.
    ///
    /// Like every call here, this is Cloudflare-gated and returns
    /// [`Error::CloudflareChallenge`] when intercepted.
    pub async fn top100(&self, category: Option<&str>) -> Result<Vec<SearchResult>> {
        let path = match category {
            Some(cat) => format!("top-100-{cat}"),
            None => "top-100".to_string(),
        };
        let html = self
            .get_html(&format!("{}/{}", self.base_url, path))
            .await?;
        Ok(model::parse_search_results(&html))
    }

    /// Fetch the magnet link for a search result by visiting its detail page.
    pub async fn magnet(&self, result: &SearchResult) -> Result<String> {
        self.magnet_at(&result.detail_path).await
    }

    /// Fetch the magnet link from a detail-page path (e.g. `/torrent/123/foo/`),
    /// as carried by [`SearchResult::detail_path`].
    pub async fn magnet_at(&self, detail_path: &str) -> Result<String> {
        let url = format!("{}{}", self.base_url, detail_path);
        let html = self.get_html(&url).await?;
        model::parse_magnet(&html)
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// Encode a query into a single URL path segment the way 1337x expects: spaces
/// become `+`, and `/` is percent-escaped so it can't break out of the segment.
fn encode_segment(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            ' ' => "+".to_string(),
            '/' => "%2F".to_string(),
            c => c.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_base_and_encodes_query() {
        assert_eq!(
            Client::with_base_url("https://1337x.to/").base_url(),
            "https://1337x.to"
        );
        assert_eq!(encode_segment(" ubuntu 20.04 "), "ubuntu+20.04");
        assert_eq!(encode_segment("a/b"), "a%2Fb");
    }
}
