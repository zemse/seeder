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
    /// A short, dim trailing descriptor for browse rows (a TPB category, a YTS
    /// rating, …). `None` when the source gives nothing extra.
    pub info: Option<String>,
    pub magnet: Magnet,
}

/// Per-source outcome: a page of hits, or an error string.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub source: Source,
    pub hits: Vec<Hit>,
    pub error: Option<String>,
    /// Whether at least one more page likely exists after this one (drives the
    /// Explore screen's load-more-on-scroll). `false` for sources/feeds that
    /// don't paginate (a TPB category Top-100 is a single 100-item list).
    pub more: bool,
}

impl Outcome {
    /// An empty, non-error, no-more-pages outcome (e.g. paging past the end of a
    /// single-page feed).
    fn empty(source: Source) -> Self {
        Outcome {
            source,
            hits: Vec::new(),
            error: None,
            more: false,
        }
    }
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

/// A browse feed: a curated, search-free listing offered by one source — a TPB
/// category (section or subcategory), the YTS latest-movies stream, or a 1337x
/// Top-100 board. The `Explore` screen lists these in a left rail per avenue.
///
/// TPB's tree is the full, static apibay taxonomy ([`apibay::category_label`]):
/// six sections (Audio, Video, Applications, Games, Porn, Other), each with its
/// subcategories — exactly what the site's Browse menu shows.
#[derive(Debug, Clone)]
pub struct Feed {
    /// Rail label (`"Recent"`, `"Video"`, `"HD Movies"`).
    pub label: String,
    /// Indent depth: `0` for a section header / top-level entry, `1` for a
    /// subcategory nested under it.
    pub indent: u8,
    /// Whether this is a section header (rendered bold) vs. a leaf feed.
    pub section: bool,
    kind: FeedKind,
}

#[derive(Debug, Clone)]
enum FeedKind {
    /// apibay precompiled Top-100 for a category token (see [`apibay::Client::top100`]):
    /// `"recent"`, a section root like `"200"`, or a subcategory code like `"207"`.
    TpbTop100(String),
    /// YTS latest-movies listing.
    YtsLatest,
    /// 1337x Top-100 board for a section slug (`None` = overall).
    X1337Top100(Option<&'static str>),
}

/// The browse feeds offered for an avenue, in rail order. The first is the
/// default loaded when the avenue is opened. Built once and cached — the lists
/// are static (TPB's tree is derived from the fixed category table).
pub fn feeds(source: Source) -> &'static [Feed] {
    use std::sync::OnceLock;
    match source {
        Source::Apibay => {
            static F: OnceLock<Vec<Feed>> = OnceLock::new();
            F.get_or_init(build_tpb_feeds)
        }
        Source::Yts => {
            static F: OnceLock<Vec<Feed>> = OnceLock::new();
            F.get_or_init(|| vec![leaf("Latest", FeedKind::YtsLatest)])
        }
        Source::X1337 => {
            static F: OnceLock<Vec<Feed>> = OnceLock::new();
            F.get_or_init(build_x1337_feeds)
        }
    }
}

/// A flat top-level feed (indent 0, not a section header).
fn leaf(label: &str, kind: FeedKind) -> Feed {
    Feed {
        label: label.to_string(),
        indent: 0,
        section: false,
        kind,
    }
}

/// Build the full TPB category tree from the static apibay taxonomy: `Recent`,
/// then each section (Audio…Other) followed by its subcategories. Every node
/// browses that category's Top-100 (`apibay` exposes one per code).
fn build_tpb_feeds() -> Vec<Feed> {
    let mut feeds = vec![leaf("Recent", FeedKind::TpbTop100("recent".into()))];
    // Sections are the `N00` codes; subcategories are `N01..N99`. We walk the
    // static `category_label` table so the tree always matches the crate.
    for section in (100..=600).step_by(100) {
        let Some(name) = apibay::category_label(section) else {
            continue;
        };
        feeds.push(Feed {
            label: name.to_string(),
            indent: 0,
            section: true,
            kind: FeedKind::TpbTop100(section.to_string()),
        });
        for code in (section + 1)..(section + 100) {
            let Some(full) = apibay::category_label(code) else {
                continue;
            };
            // Use the leaf after "Section > Leaf".
            let leaf_label = full.rsplit('>').next().unwrap_or(full).trim();
            feeds.push(Feed {
                label: leaf_label.to_string(),
                indent: 1,
                section: false,
                kind: FeedKind::TpbTop100(code.to_string()),
            });
        }
    }
    feeds
}

fn build_x1337_feeds() -> Vec<Feed> {
    [
        ("Top 100", None),
        ("Movies", Some("movies")),
        ("TV", Some("television")),
        ("Games", Some("games")),
        ("Music", Some("music")),
        ("Apps", Some("applications")),
        ("Anime", Some("anime")),
        ("Docs", Some("documentaries")),
    ]
    .into_iter()
    .map(|(label, slug)| leaf(label, FeedKind::X1337Top100(slug)))
    .collect()
}

/// Load one (zero-based) page of a browse feed, returning a single-source
/// [`Outcome`]. A source error (blocked 1337x, unreachable YTS) is captured in
/// the outcome, never panics. Page sizes vary by source; only feeds that
/// actually paginate return `more = true` (see [`Outcome::more`]).
pub async fn browse(source: Source, feed_index: usize, page: u32) -> Outcome {
    let feeds = feeds(source);
    let kind = feeds
        .get(feed_index)
        .or_else(|| feeds.first())
        .map(|f| f.kind.clone());
    match kind {
        Some(FeedKind::TpbTop100(token)) => browse_tpb(&token, page).await,
        Some(FeedKind::YtsLatest) => browse_yts_latest(page).await,
        Some(FeedKind::X1337Top100(cat)) => browse_x1337(cat, page).await,
        None => Outcome::empty(source), // unreachable: every avenue has feeds
    }
}

/// Search a single source (the Explore search box, scoped to the active avenue),
/// one zero-based `page` at a time.
pub async fn search_one(source: Source, query: &str, page: u32) -> Outcome {
    match source {
        Source::Apibay => search_apibay(query, page).await,
        Source::Yts => search_yts(query, page).await,
        Source::X1337 => search_x1337(query, page).await,
    }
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

/// Normalise an apibay torrent list into an [`Outcome`] (`more` defaults off;
/// the caller sets it for the paginating "Recent" feed).
fn apibay_outcome(result: apibay::Result<Vec<apibay::Torrent>>) -> Outcome {
    match result {
        Ok(list) => Outcome {
            source: Source::Apibay,
            hits: list.into_iter().map(apibay_hit).collect(),
            error: None,
            more: false,
        },
        Err(e) => Outcome {
            source: Source::Apibay,
            hits: Vec::new(),
            error: Some(e.to_string()),
            more: false,
        },
    }
}

fn apibay_hit(t: apibay::Torrent) -> Hit {
    // Show the leaf category (e.g. "HD Movies" from "Video > HD Movies").
    let info = t
        .category_label()
        .and_then(|l| l.rsplit('>').next())
        .map(|s| s.trim().to_string());
    Hit {
        source: Source::Apibay,
        name: t.name.clone(),
        seeders: t.seeders,
        leechers: t.leechers,
        size: human_bytes(t.size),
        info,
        magnet: Magnet::Ready(t.magnet()),
    }
}

/// apibay's `q.php` returns a single fixed result set (~100) and ignores a page
/// param, so search is page-0 only.
async fn search_apibay(query: &str, page: u32) -> Outcome {
    if page > 0 {
        return Outcome::empty(Source::Apibay);
    }
    let client = apibay::Client::with_http_client(http(), apibay::DEFAULT_BASE_URL);
    apibay_outcome(client.search(query).await)
}

/// Browse a TPB feed. Only the all-categories **Recent** stream paginates (via
/// apibay's precompiled `data_top100_recent_<page>.json`, ~50/page); a specific
/// category exposes a single 100-item Top-100 with no deeper pages.
async fn browse_tpb(token: &str, page: u32) -> Outcome {
    let client = apibay::Client::with_http_client(http(), apibay::DEFAULT_BASE_URL);
    if token == "recent" {
        let mut o = apibay_outcome(client.top100_recent_page(page).await);
        // A full page implies another likely follows; the tail page 404s, which
        // surfaces as an error and stops the load.
        o.more = o.error.is_none() && o.hits.len() >= 50;
        o
    } else {
        if page > 0 {
            return Outcome::empty(Source::Apibay);
        }
        apibay_outcome(client.top100(token).await)
    }
}

/// Normalise a YTS movie list into an [`Outcome`], flattening each movie's
/// quality variants into one [`Hit`] apiece.
fn yts_outcome(result: yts::Result<Vec<yts::Movie>>) -> Outcome {
    match result {
        Ok(movies) => {
            let mut hits = Vec::new();
            for m in movies {
                let rating = (m.rating > 0.0).then(|| format!("★ {:.1}", m.rating));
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
                        info: rating.clone(),
                        magnet: Magnet::Ready(m.magnet(t)),
                    });
                }
            }
            Outcome { source: Source::Yts, hits, error: None, more: false }
        }
        Err(e) => Outcome {
            source: Source::Yts,
            hits: Vec::new(),
            error: Some(e.to_string()),
            more: false,
        },
    }
}

/// Build a YTS [`Outcome`] from a paginated [`MovieList`], deriving `more` from
/// the reported total movie count.
fn yts_outcome_from_list(result: yts::Result<yts::MovieList>) -> Outcome {
    match result {
        Ok(list) => {
            let seen = (list.page_number as u64) * (list.limit as u64);
            let more = seen < list.movie_count;
            let mut o = yts_outcome(Ok(list.movies));
            o.more = more;
            o
        }
        Err(e) => yts_outcome(Err(e)),
    }
}

async fn search_yts(query: &str, page: u32) -> Outcome {
    let client = yts::Client::with_http_client(http(), yts::DEFAULT_BASE_URL);
    yts_outcome_from_list(client.search_page(query, 50, page + 1).await)
}

async fn browse_yts_latest(page: u32) -> Outcome {
    let client = yts::Client::with_http_client(http(), yts::DEFAULT_BASE_URL);
    // 50 is YTS's per-page max; YTS pages are 1-based.
    yts_outcome_from_list(client.list_movies(50, page + 1).await)
}

/// Normalise a 1337x result list into an [`Outcome`]. Magnets are resolved
/// lazily (a detail-page fetch) only when a hit is actually added.
fn x1337_outcome(result: x1337::Result<Vec<x1337::SearchResult>>) -> Outcome {
    match result {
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
                    info: None,
                    magnet: Magnet::X1337 {
                        base_url: x1337::DEFAULT_BASE_URL.to_string(),
                        detail_path: r.detail_path,
                    },
                })
                .collect(),
            error: None,
            more: false,
        },
        Err(e) => Outcome {
            source: Source::X1337,
            hits: Vec::new(),
            error: Some(e.to_string()),
            more: false,
        },
    }
}

/// 1337x search pages are 1-based and hold ~20 rows; a full page implies more.
async fn search_x1337(query: &str, page: u32) -> Outcome {
    let client = x1337::Client::with_http_client(http(), x1337::DEFAULT_BASE_URL);
    let mut o = x1337_outcome(client.search_in_category(query, None, page + 1).await);
    o.more = o.error.is_none() && o.hits.len() >= 20;
    o
}

/// 1337x Top-100 boards are a single page.
async fn browse_x1337(category: Option<&str>, page: u32) -> Outcome {
    if page > 0 {
        return Outcome::empty(Source::X1337);
    }
    let client = x1337::Client::with_http_client(http(), x1337::DEFAULT_BASE_URL);
    x1337_outcome(client.top100(category).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tpb_tree_covers_full_taxonomy_with_subcategories() {
        let feeds = feeds(Source::Apibay);

        // Recent + 6 section headers + every subcategory in the static table.
        assert_eq!(feeds[0].label, "Recent");
        let sections: Vec<&str> = feeds
            .iter()
            .filter(|f| f.section)
            .map(|f| f.label.as_str())
            .collect();
        assert_eq!(
            sections,
            ["Audio", "Video", "Applications", "Games", "Porn", "Other"]
        );

        // Section headers sit at indent 0; their subcategories at indent 1.
        let subs: Vec<&str> = feeds
            .iter()
            .filter(|f| f.indent == 1)
            .map(|f| f.label.as_str())
            .collect();
        for expected in ["HD Movies", "FLAC", "Comics", "PC", "Android"] {
            assert!(subs.contains(&expected), "missing subcategory {expected}");
        }
        // The leaf label is just the part after "Section > Leaf".
        assert!(!subs.iter().any(|l| l.contains('>')));
        // A real tree, not a flat handful.
        assert!(feeds.len() > 40, "expected the full tree, got {}", feeds.len());
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Hit the live browse feeds. Run with:
    ///   cargo test --bin seeder browse_feeds_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits live TPB / YTS / 1337x"]
    async fn browse_feeds_live() {
        for source in [Source::Apibay, Source::Yts, Source::X1337] {
            let o = browse(source, 0, 0).await;
            let label = source.label();
            match &o.error {
                Some(e) => println!("{label}: ERROR {e}"),
                None => {
                    println!("{label}: {} items (more={})", o.hits.len(), o.more);
                    for h in o.hits.iter().take(3) {
                        println!("   ↑{:<6} {:<10} {}", h.seeders, h.size, h.name);
                    }
                }
            }
        }
    }

    /// Verify TPB "Recent" actually paginates: page 1 differs from page 0.
    #[tokio::test]
    #[ignore = "hits live TPB"]
    async fn tpb_recent_paginates_live() {
        let p0 = browse(Source::Apibay, 0, 0).await; // feed 0 = Recent
        let p1 = browse(Source::Apibay, 0, 1).await;
        println!(
            "recent p0: {} items (more={}); p1: {} items (more={})",
            p0.hits.len(),
            p0.more,
            p1.hits.len(),
            p1.more
        );
        println!("p0[0]: {}", p0.hits.first().map(|h| h.name.as_str()).unwrap_or("-"));
        println!("p1[0]: {}", p1.hits.first().map(|h| h.name.as_str()).unwrap_or("-"));
        assert!(p0.more, "page 0 should report more pages");
        assert!(!p0.hits.is_empty() && !p1.hits.is_empty());
        assert_ne!(
            p0.hits.first().map(|h| &h.name),
            p1.hits.first().map(|h| &h.name),
            "page 1 should differ from page 0"
        );
    }
}
