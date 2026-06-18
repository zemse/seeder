//! The data model: [`MovieList`] → [`Movie`] → [`Torrent`], plus magnet helpers.

use serde::Deserialize;

use crate::de;

/// A page of movies, as returned by `list_movies` / a search.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MovieList {
    /// Total movies matching the query (across all pages).
    #[serde(deserialize_with = "de::u64_lenient")]
    pub movie_count: u64,
    /// Page size used.
    #[serde(deserialize_with = "de::u32_lenient")]
    pub limit: u32,
    /// 1-based page number returned.
    #[serde(deserialize_with = "de::u32_lenient")]
    pub page_number: u32,
    /// The movies on this page.
    pub movies: Vec<Movie>,
}

/// A single movie and its available torrents.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Movie {
    /// YTS movie id (use with [`Client::movie_details`](crate::Client::movie_details)).
    #[serde(deserialize_with = "de::u64_lenient")]
    pub id: u64,
    /// IMDb code, e.g. `"tt0372784"`.
    pub imdb_code: String,
    pub title: String,
    pub title_long: String,
    pub slug: String,
    #[serde(deserialize_with = "de::u32_lenient")]
    pub year: u32,
    /// IMDb-style rating out of 10.
    #[serde(deserialize_with = "de::f32_lenient")]
    pub rating: f32,
    /// Runtime in minutes.
    #[serde(deserialize_with = "de::u32_lenient")]
    pub runtime: u32,
    pub genres: Vec<String>,
    pub language: String,
    pub summary: String,
    pub yt_trailer_code: String,
    /// One entry per available quality/codec.
    pub torrents: Vec<Torrent>,
}

/// One downloadable torrent for a movie (a specific quality + codec).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Torrent {
    /// `.torrent` file URL on YTS.
    pub url: String,
    /// 40-char hex info-hash — the basis for the magnet link.
    pub hash: String,
    /// Display quality, e.g. `"1080p"`, `"2160p"`.
    pub quality: String,
    /// Codec / source type, e.g. `"bluray"`, `"web"` (YTS calls this `type`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Video codec, e.g. `"x264"`, `"x265"`.
    pub video_codec: String,
    #[serde(deserialize_with = "de::u32_lenient")]
    pub seeds: u32,
    #[serde(deserialize_with = "de::u32_lenient")]
    pub peers: u32,
    /// Human size string, e.g. `"2.1 GB"`.
    pub size: String,
    /// Size in bytes.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub size_bytes: u64,
    pub date_uploaded: String,
    #[serde(deserialize_with = "de::u64_lenient")]
    pub date_uploaded_unix: u64,
}

/// YTS's standard tracker set, embedded into magnet links.
const TRACKERS: &[&str] = &[
    "udp://open.demonii.com:1337/announce",
    "udp://tracker.openbittorrent.com:80",
    "udp://tracker.coppersurfer.tk:6969",
    "udp://glotorrents.pw:6969/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://torrent.gresille.org:80/announce",
    "udp://p4p.arenabg.com:1337",
    "udp://tracker.leechers-paradise.org:6969",
];

impl Movie {
    /// A magnet link for one of this movie's torrents, named
    /// `"<title> (<year>) [<quality>] [<codec>]"`.
    pub fn magnet(&self, torrent: &Torrent) -> String {
        let name = format!(
            "{} ({}) [{}] [{}]",
            self.title, self.year, torrent.quality, torrent.video_codec
        );
        torrent.magnet(&name)
    }

    /// Magnet links for every torrent of this movie (one per quality/codec).
    pub fn magnets(&self) -> Vec<String> {
        self.torrents.iter().map(|t| self.magnet(t)).collect()
    }
}

impl Torrent {
    /// Build a magnet link for this torrent using `display_name` as the `dn`,
    /// with YTS's standard tracker set. See also [`Movie::magnet`].
    pub fn magnet(&self, display_name: &str) -> String {
        let mut s = format!(
            "magnet:?xt=urn:btih:{}&dn={}",
            self.hash,
            percent_encode(display_name),
        );
        for tr in TRACKERS {
            s.push_str("&tr=");
            s.push_str(&percent_encode(tr));
        }
        s
    }
}

/// Percent-encode for a magnet query value (everything but RFC 3986 unreserved).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // A trimmed-down real YTS movie object.
    const MOVIE: &str = r#"{
        "id": 24, "imdb_code": "tt0372784", "title": "Batman Begins",
        "title_long": "Batman Begins (2005)", "slug": "batman-begins-2005",
        "year": 2005, "rating": 8.2, "runtime": 140, "genres": ["Action","Crime"],
        "language": "en", "summary": "…", "yt_trailer_code": "neY2xVmOfUM",
        "torrents": [
          {"url":"https://yts.mx/torrent/x.torrent","hash":"ABCDEF0123",
           "quality":"1080p","type":"bluray","video_codec":"x264",
           "seeds":120,"peers":"7","size":"1.8 GB","size_bytes":1932735283,
           "date_uploaded":"2015-01-01 00:00:00","date_uploaded_unix":1420070400}
        ]
    }"#;

    #[test]
    fn parses_movie_with_mixed_types() {
        let m: Movie = serde_json::from_str(MOVIE).unwrap();
        assert_eq!(m.id, 24);
        assert_eq!(m.year, 2005);
        assert_eq!(m.rating, 8.2);
        assert_eq!(m.torrents.len(), 1);
        let t = &m.torrents[0];
        assert_eq!(t.seeds, 120);
        assert_eq!(t.peers, 7); // "7" string → 7
        assert_eq!(t.size_bytes, 1932735283);
        assert_eq!(t.video_codec, "x264");
    }

    #[test]
    fn builds_named_magnet() {
        let m: Movie = serde_json::from_str(MOVIE).unwrap();
        let magnet = &m.magnets()[0];
        assert!(magnet.starts_with("magnet:?xt=urn:btih:ABCDEF0123&dn=Batman%20Begins%20%282005%29%20%5B1080p%5D%20%5Bx264%5D"));
        assert!(magnet.contains("&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce"));
    }

    #[test]
    fn tolerates_missing_and_extra_fields() {
        // No torrents, unknown field, year as string — must not panic.
        let m: Movie =
            serde_json::from_str(r#"{"title":"X","year":"1999","brand_new":{"a":1}}"#).unwrap();
        assert_eq!(m.title, "X");
        assert_eq!(m.year, 1999);
        assert!(m.torrents.is_empty());
        assert!(m.magnets().is_empty());
    }
}
