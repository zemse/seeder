//! Async, fault-tolerant Rust client for the **apibay** JSON API — the backend
//! that powers [thepiratebay.org](https://thepiratebay.org) and its many mirrors.
//!
//! apibay is a tiny, unauthenticated API. This crate covers its full surface —
//! the same endpoints the website uses: search ([`Client::search`] / `q.php`),
//! details ([`Client::details`] / `t.php`), the file list ([`Client::files`] /
//! `f.php`), the precompiled top-100 lists ([`Client::top100`]), and the
//! pagination count ([`Client::count`]). It is also *inconsistent*: `q.php`
//! returns every field as a JSON string while `t.php` returns numbers as
//! numbers, `f.php` wraps each value in a `{"0": …}` object, fields come and go
//! between deployments, and values may be `null`. This crate absorbs that
//! variance with **lenient deserialization** — a missing or wrongly-typed field
//! degrades to a default instead of panicking or failing the whole response.
//! Only a transport failure, or a body that isn't valid JSON *at all*, surfaces
//! as an [`Error`].
//!
//! # Example
//!
//! ```no_run
//! # async fn run() -> apibay::Result<()> {
//! let client = apibay::Client::new();          // or ::with_base_url("https://mirror…")
//! for t in client.search("ubuntu").await? {
//!     println!("{:>5} seeders  {}", t.seeders, t.name);
//!     println!("  {}", t.magnet());             // ready to hand to a torrent client
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Point it at a mirror, a proxy, or a mock server with
//! [`Client::with_base_url`], or supply your own [`reqwest::Client`] (timeouts,
//! proxy, user-agent) via [`Client::with_http_client`].

mod category;
mod client;
mod de;
mod error;
mod model;

pub use category::category_label;
pub use client::{Client, DEFAULT_BASE_URL};
pub use error::{Error, Result};
pub use model::{Torrent, TorrentFile};
