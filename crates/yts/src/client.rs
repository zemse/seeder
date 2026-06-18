//! The async HTTP client.

use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::{Error, Movie, MovieList, Result};

/// The canonical YTS API base URL.
pub const DEFAULT_BASE_URL: &str = "https://yts.mx/api/v2";

/// An async client for the YTS / YIFY movie-torrent JSON API.
///
/// Cheap to clone. Point it at [`DEFAULT_BASE_URL`] with [`Client::new`], or at
/// a mirror / proxy / mock server with [`Client::with_base_url`].
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: String,
}

/// YTS wraps every response in `{ status, status_message, data }`.
#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    status: String,
    #[serde(default)]
    status_message: String,
    #[serde(default)]
    data: T,
}

/// `data` shape of `movie_details.json`.
#[derive(Deserialize, Default)]
struct MovieData {
    #[serde(default)]
    movie: Movie,
}

impl Client {
    /// A client targeting the default YTS base URL ([`DEFAULT_BASE_URL`]).
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    /// A client targeting `base_url` — a mirror, a proxy, or a mock server. A
    /// trailing slash is fine; it's trimmed.
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self::with_http_client(reqwest::Client::new(), base_url)
    }

    /// A client over a caller-supplied [`reqwest::Client`] (timeouts, proxy,
    /// user-agent) pointed at `base_url`.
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

    /// GET `<base>/<path>`, unwrap the YTS envelope, and return its `data`.
    async fn get<T: DeserializeOwned + Default>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let body = self
            .http
            .get(format!("{}/{}", self.base_url, path))
            .query(query)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let env: Envelope<T> = serde_json::from_str(&body)?;
        if env.status != "ok" {
            return Err(Error::Api {
                status: env.status,
                message: env.status_message,
            });
        }
        Ok(env.data)
    }

    /// Search movies by title/keyword (first page, up to 20 results).
    pub async fn search(&self, query: &str) -> Result<Vec<Movie>> {
        Ok(self.search_page(query, 20, 1).await?.movies)
    }

    /// Search with explicit `limit` (1–50) and 1-based `page`, returning the
    /// full [`MovieList`] (with `movie_count` for pagination).
    pub async fn search_page(&self, query: &str, limit: u32, page: u32) -> Result<MovieList> {
        self.get(
            "list_movies.json",
            &[
                ("query_term", query.to_string()),
                ("limit", limit.to_string()),
                ("page", page.to_string()),
            ],
        )
        .await
    }

    /// Browse movies with no search term (YTS's default listing).
    pub async fn list_movies(&self, limit: u32, page: u32) -> Result<MovieList> {
        self.get(
            "list_movies.json",
            &[("limit", limit.to_string()), ("page", page.to_string())],
        )
        .await
    }

    /// Full details for one movie id (includes the long description and all
    /// torrents).
    pub async fn movie_details(&self, id: u64) -> Result<Movie> {
        let data: MovieData = self
            .get("movie_details.json", &[("movie_id", id.to_string())])
            .await?;
        Ok(data.movie)
    }

    /// Up to 4 movies similar to the given id.
    pub async fn movie_suggestions(&self, id: u64) -> Result<Vec<Movie>> {
        let list: MovieList = self
            .get("movie_suggestions.json", &[("movie_id", id.to_string())])
            .await?;
        Ok(list.movies)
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
    fn trims_trailing_slash() {
        assert_eq!(
            Client::with_base_url("https://yts.mx/api/v2/").base_url(),
            "https://yts.mx/api/v2"
        );
        assert_eq!(Client::new().base_url(), DEFAULT_BASE_URL);
    }
}
