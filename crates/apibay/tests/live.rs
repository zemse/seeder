//! Live integration tests against the real apibay API.
//!
//! Ignored by default — they hit the network and depend on apibay being up.
//! Run explicitly with:
//!
//! ```sh
//! cargo test -p apibay --test live -- --ignored
//! ```

use apibay::Client;

#[tokio::test]
#[ignore = "hits the live apibay API"]
async fn search_returns_parsed_results() {
    let r = Client::new().search("debian iso").await.expect("search");
    assert!(!r.is_empty(), "expected results");
    // Numeric fields actually parsed (not left at 0 because they came as strings).
    assert!(r.iter().any(|t| t.size > 0));
    assert!(r.iter().all(|t| t.info_hash.len() >= 32));
    assert!(r.iter().all(|t| !t.is_empty_sentinel()));
}

#[tokio::test]
#[ignore = "hits the live apibay API"]
async fn top100_recent_and_category() {
    let c = Client::new();
    assert!(!c.top100("recent").await.expect("recent").is_empty());
    assert!(!c.top100("300").await.expect("apps").is_empty());
    assert!(!c.top100_recent_page(0).await.expect("page0").is_empty());
}

#[tokio::test]
#[ignore = "hits the live apibay API"]
async fn details_and_files() {
    let c = Client::new();
    let results = c.search("debian").await.expect("search");
    let id = results.first().expect("at least one result").id;
    let d = c.details(id).await.expect("details");
    assert_eq!(d.id, id);
    // files() may legitimately be empty (apibay has no stored filelist) — just
    // assert it resolves without error.
    let _files = c.files(id).await.expect("files");
}

#[tokio::test]
#[ignore = "hits the live apibay API"]
async fn count_is_numeric() {
    // `pcnt:recent` is what the site uses to size its recent-list pager.
    let _n = Client::new().count("recent").await.expect("count");
}
