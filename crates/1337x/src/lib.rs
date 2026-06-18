//! Async Rust client for **1337x** (crate `x1337` — Rust crate names can't start
//! with a digit).
//!
//! 1337x has no JSON API, so this scrapes the site's HTML: a search returns
//! [`SearchResult`] rows, and [`Client::magnet`] fetches a result's detail page
//! to extract its magnet link.
//!
//! **Important:** 1337x sits behind Cloudflare, which challenges plain HTTP
//! clients. When that happens, calls return [`Error::CloudflareChallenge`]
//! rather than garbage — it works from a network/IP Cloudflare doesn't gate, or
//! when you supply a [`reqwest::Client`] carrying a solved clearance cookie via
//! [`Client::with_http_client`]. The sibling `apibay` and `yts` crates (clean
//! JSON APIs) are more reliable sources where they have the content.
//!
//! # Example
//!
//! ```no_run
//! # async fn run() -> x1337::Result<()> {
//! let client = x1337::Client::new();
//! let results = client.search("ubuntu").await?;   // Err(CloudflareChallenge) if gated
//! if let Some(top) = results.first() {
//!     println!("{} — {} seeders", top.name, top.seeders);
//!     println!("  {}", client.magnet(top).await?);
//! }
//! # Ok(())
//! # }
//! ```

mod client;
mod error;
mod model;

pub use client::{Client, DEFAULT_BASE_URL, MIRRORS};
pub use error::{Error, Result};
pub use model::SearchResult;
