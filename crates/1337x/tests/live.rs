//! Live integration test against 1337x. Ignored by default — run with
//! `cargo test -p x1337 --test live -- --ignored`.
//!
//! A Cloudflare block is an *expected* outcome here (the site gates datacenter
//! IPs), so the test accepts either real results or `CloudflareChallenge`; only
//! an unexpected error fails it.

use x1337::{Client, Error};

#[tokio::test]
#[ignore = "hits live 1337x (commonly Cloudflare-blocked from datacenters)"]
async fn search_returns_results_or_cloudflare() {
    match Client::new().search("ubuntu").await {
        Ok(results) => {
            for r in &results {
                assert!(!r.name.is_empty());
                assert!(r.detail_path.starts_with('/'));
            }
            // If we got real rows, the first should yield a magnet.
            if let Some(top) = results.first() {
                match Client::new().magnet(top).await {
                    Ok(m) => assert!(m.starts_with("magnet:")),
                    Err(Error::CloudflareChallenge { .. }) => {}
                    Err(e) => panic!("unexpected magnet error: {e}"),
                }
            }
        }
        Err(Error::CloudflareChallenge { .. }) => { /* expected when gated */ }
        Err(e) => panic!("unexpected error: {e}"),
    }
}
