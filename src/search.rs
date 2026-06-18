//! Aggregated torrent search across every source crate (apibay / YTS / 1337x).
//!
//! Each source is queried concurrently and independently: one source failing
//! (a blocked 1337x, an unreachable YTS) yields an [`Outcome`] with an `error`
//! rather than sinking the whole search. Results are normalised into [`Hit`]s
//! so the TUI renders them uniformly. Magnet links are resolved up front where
//! the API gives them (apibay, YTS) and lazily for 1337x (which needs a
//! detail-page fetch) — see [`resolve_magnet`].

use std::time::Duration;

use crate::util::human_bytes;

/// Which source a [`Hit`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Apibay,
    Yts,
    X1337,
}

impl Source {
    /// Short label for the UI.
    pub fn label(self) -> &'static str {
        match self {
            Source::Apibay => "TPB",
            Source::Yts => "YTS",
            Source::X1337 => "1337x",
        }
    }
}

/// How to obtain a hit's magnet link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Magnet {
    /// Already known (apibay, YTS build it from the info-hash).
    Ready(String),
    /// 1337x: must fetch the detail page; carries the base URL + detail path.
    X1337 {
        base_url: String,
        detail_path: String,
    },
}

/// One search result, normalised across sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub source: Source,
    pub name: String,
    pub seeders: u64,
    pub leechers: u64,
    /// Human-readable size string (e.g. `"2.9 GiB"`).
    pub size: String,
    pub magnet: Magnet,
}

/// Per-source outcome: its hits, or an error string.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub source: Source,
    pub hits: Vec<Hit>,
    pub error: Option<String>,
}

/// A shared HTTP client with a sane timeout and browser-ish user-agent, so a
/// slow or hung source can't stall the whole search.
fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        )
        .build()
        .unwrap_or_default()
}

/// Search every source concurrently, returning one [`Outcome`] per source.
pub async fn search_all(query: &str) -> Vec<Outcome> {
    let (a, y, x) = tokio::join!(search_apibay(query), search_yts(query), search_x1337(query),);
    vec![a, y, x]
}

/// Resolve a hit's magnet link, fetching the 1337x detail page if needed.
pub async fn resolve_magnet(magnet: &Magnet) -> anyhow::Result<String> {
    match magnet {
        Magnet::Ready(m) => Ok(m.clone()),
        Magnet::X1337 {
            base_url,
            detail_path,
        } => {
            let client = x1337::Client::with_http_client(http(), base_url.clone());
            Ok(client.magnet_at(detail_path).await?)
        }
    }
}

async fn search_apibay(query: &str) -> Outcome {
    let client = apibay::Client::with_http_client(http(), apibay::DEFAULT_BASE_URL);
    match client.search(query).await {
        Ok(list) => Outcome {
            source: Source::Apibay,
            hits: list
                .into_iter()
                .map(|t| Hit {
                    source: Source::Apibay,
                    name: t.name.clone(),
                    seeders: t.seeders,
                    leechers: t.leechers,
                    size: human_bytes(t.size),
                    magnet: Magnet::Ready(t.magnet()),
                })
                .collect(),
            error: None,
        },
        Err(e) => Outcome {
            source: Source::Apibay,
            hits: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

async fn search_yts(query: &str) -> Outcome {
    let client = yts::Client::with_http_client(http(), yts::DEFAULT_BASE_URL);
    match client.search(query).await {
        Ok(movies) => {
            let mut hits = Vec::new();
            for m in movies {
                for t in &m.torrents {
                    hits.push(Hit {
                        source: Source::Yts,
                        name: format!(
                            "{} ({}) [{}] [{}]",
                            m.title, m.year, t.quality, t.video_codec
                        ),
                        seeders: t.seeds as u64,
                        leechers: t.peers as u64,
                        size: t.size.clone(),
                        magnet: Magnet::Ready(m.magnet(t)),
                    });
                }
            }
            Outcome {
                source: Source::Yts,
                hits,
                error: None,
            }
        }
        Err(e) => Outcome {
            source: Source::Yts,
            hits: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

async fn search_x1337(query: &str) -> Outcome {
    let client = x1337::Client::with_http_client(http(), x1337::DEFAULT_BASE_URL);
    match client.search(query).await {
        Ok(results) => Outcome {
            source: Source::X1337,
            hits: results
                .into_iter()
                .map(|r| Hit {
                    source: Source::X1337,
                    name: r.name,
                    seeders: r.seeders,
                    leechers: r.leechers,
                    size: r.size,
                    magnet: Magnet::X1337 {
                        base_url: x1337::DEFAULT_BASE_URL.to_string(),
                        detail_path: r.detail_path,
                    },
                })
                .collect(),
            error: None,
        },
        Err(e) => Outcome {
            source: Source::X1337,
            hits: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}
