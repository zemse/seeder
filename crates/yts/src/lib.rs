//! Async, fault-tolerant Rust client for the **YTS / YIFY** movie-torrent JSON
//! API (`https://yts.mx/api/v2`).
//!
//! YTS indexes *movies* only, but its API is clean and well-typed: each
//! [`Movie`] carries multiple [`Torrent`]s (one per quality/codec — 720p, 1080p,
//! 2160p, x264/x265). Magnet links aren't returned directly; build them from a
//! torrent's hash with [`Movie::magnet`] / [`Torrent::magnet`].
//!
//! Like the sibling `apibay` crate, fields are defaulted and leniently parsed,
//! so a missing or retyped field degrades to a default rather than failing the
//! whole response; only a transport error or a non-JSON body surfaces as an
//! [`Error`].
//!
//! # Example
//!
//! ```no_run
//! # async fn run() -> yts::Result<()> {
//! let client = yts::Client::new();                  // or ::with_base_url(mirror)
//! for movie in client.search("batman").await? {
//!     println!("{} ({})", movie.title, movie.year);
//!     for m in movie.magnets() {
//!         println!("  {m}");
//!     }
//! }
//! # Ok(())
//! # }
//! ```

mod client;
mod de;
mod error;
mod model;

pub use client::{Client, DEFAULT_BASE_URL};
pub use error::{Error, Result};
pub use model::{Movie, MovieList, Torrent};
