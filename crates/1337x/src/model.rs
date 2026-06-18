//! Result type and the (pure, testable) HTML parsing for 1337x pages.

use scraper::{ElementRef, Html, Selector};

use crate::error::{Error, Result};

/// One row from a 1337x search-results page.
///
/// The magnet link is **not** on the results page — fetch it with
/// [`Client::magnet`](crate::Client::magnet), which visits `detail_path`.
#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    /// Torrent title.
    pub name: String,
    /// Site-relative path to the detail page, e.g. `/torrent/123/ubuntu/`.
    pub detail_path: String,
    /// Connected seeders.
    pub seeders: u64,
    /// Connected leechers.
    pub leechers: u64,
    /// Human size string as shown, e.g. `"2.9 GB"`.
    pub size: String,
}

/// Does this body look like a Cloudflare interstitial rather than real content?
pub(crate) fn looks_like_cloudflare(body: &str) -> bool {
    body.contains("Just a moment")
        || body.contains("cf-browser-verification")
        || body.contains("/cdn-cgi/challenge-platform")
        || body.contains("Checking if the site connection is secure")
}

/// Parse a 1337x search-results page into rows. Pure — no network — so the
/// selectors can be unit-tested against fixture HTML.
pub(crate) fn parse_search_results(html: &str) -> Vec<SearchResult> {
    let doc = Html::parse_document(html);
    let row = sel("tbody tr");
    // The name cell has two <a>: a category icon, then the title link.
    let name = sel("td.coll-1 a:nth-child(2)");
    let seeders = sel("td.coll-2");
    let leechers = sel("td.coll-3");
    let size = sel("td.coll-4");

    let mut out = Vec::new();
    for tr in doc.select(&row) {
        let Some(a) = tr.select(&name).next() else {
            continue;
        };
        let detail_path = a.value().attr("href").unwrap_or_default().to_string();
        let title = a.text().collect::<String>().trim().to_string();
        if title.is_empty() || detail_path.is_empty() {
            continue;
        }
        out.push(SearchResult {
            name: title,
            detail_path,
            seeders: tr.select(&seeders).next().map(int_text).unwrap_or(0),
            leechers: tr.select(&leechers).next().map(int_text).unwrap_or(0),
            // The size cell nests a <span> with a seed count; take direct text.
            size: tr.select(&size).next().map(direct_text).unwrap_or_default(),
        });
    }
    out
}

/// Extract the first magnet link from a 1337x detail page.
pub(crate) fn parse_magnet(html: &str) -> Result<String> {
    let doc = Html::parse_document(html);
    doc.select(&sel("a[href^='magnet:']"))
        .next()
        .and_then(|a| a.value().attr("href"))
        .map(str::to_string)
        .ok_or_else(|| Error::Parse("no magnet link on detail page".into()))
}

/// Parse a constant, known-valid CSS selector. (Panics only on a programming
/// error — a malformed literal selector — never on input data.)
fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("valid CSS selector")
}

fn int_text(e: ElementRef) -> u64 {
    e.text()
        .collect::<String>()
        .trim()
        .replace(',', "")
        .parse()
        .unwrap_or(0)
}

/// Direct text of an element, excluding nested element text (1337x's size cell
/// hides a seed-count `<span>` inside it).
fn direct_text(e: ElementRef) -> String {
    e.children()
        .filter_map(|n| n.value().as_text().map(|t| t.to_string()))
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESULTS_HTML: &str = r#"
    <table class="table-list"><tbody>
      <tr>
        <td class="coll-1 name">
          <a href="/sort-cat/" class="icon"><i></i></a>
          <a href="/torrent/123456/Ubuntu-20-04-Desktop/">Ubuntu 20.04 Desktop amd64</a>
        </td>
        <td class="coll-2 seeds">1,500</td>
        <td class="coll-3 leeches">42</td>
        <td class="coll-date">Jan. 1st '24</td>
        <td class="coll-4 size mob-uploader">2.9 GB<span class="seeds mob-vip">1,500</span></td>
      </tr>
    </tbody></table>"#;

    #[test]
    fn parses_a_results_row() {
        let rows = parse_search_results(RESULTS_HTML);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.name, "Ubuntu 20.04 Desktop amd64");
        assert_eq!(r.detail_path, "/torrent/123456/Ubuntu-20-04-Desktop/");
        assert_eq!(r.seeders, 1500); // comma stripped
        assert_eq!(r.leechers, 42);
        assert_eq!(r.size, "2.9 GB"); // nested seed-count span excluded
    }

    #[test]
    fn finds_magnet_on_detail_page() {
        let html = r#"<html><body>
            <a class="l" href="magnet:?xt=urn:btih:DEADBEEF&dn=x">Magnet Download</a>
        </body></html>"#;
        assert_eq!(
            parse_magnet(html).unwrap(),
            "magnet:?xt=urn:btih:DEADBEEF&dn=x"
        );
        assert!(parse_magnet("<html></html>").is_err());
    }

    #[test]
    fn detects_cloudflare_interstitial() {
        assert!(looks_like_cloudflare(
            "<title>Just a moment...</title><div>Checking if the site connection is secure</div>"
        ));
        assert!(!looks_like_cloudflare("<table class=\"table-list\">…"));
    }
}
