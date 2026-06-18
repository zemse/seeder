//! The data model: a single [`Torrent`] type covering both the search-row and
//! detail responses, plus magnet-link helpers.

use serde::Deserialize;

use crate::{category, de};

/// One torrent as returned by apibay's `q.php` (search) or `t.php` (details).
///
/// Both endpoints map onto this one struct: detail-only fields (`descr`) are
/// `Option` and stay `None` for search rows. Every field is defaulted and
/// leniently parsed (`#[serde(default)]` on the struct + per-field lenient
/// deserializers), so a missing, retyped, or null field yields a default rather
/// than failing the decode. Unknown fields are ignored, so apibay adding new
/// ones never breaks parsing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Torrent {
    /// Numeric torrent id (apibay's primary key; `0` for the no-results row).
    #[serde(deserialize_with = "de::u64_lenient")]
    pub id: u64,
    /// Display name / title.
    pub name: String,
    /// 40-char hex info-hash (uppercase, as apibay returns it).
    pub info_hash: String,
    /// Connected seeders, as last seen by the tracker scrape.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub seeders: u64,
    /// Connected leechers.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub leechers: u64,
    /// Number of files in the torrent.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub num_files: u64,
    /// Total size in bytes.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub size: u64,
    /// Uploader's username (`"Anonymous"` when not attributed).
    pub username: String,
    /// Upload time, seconds since the Unix epoch.
    #[serde(deserialize_with = "de::u64_lenient")]
    pub added: u64,
    /// Numeric category code; see [`Torrent::category_label`].
    #[serde(deserialize_with = "de::u64_lenient")]
    pub category: u64,
    /// Uploader trust level: `"vip"`, `"trusted"`, `"member"`, …
    pub status: String,
    /// IMDb id, when present (movies / TV).
    #[serde(deserialize_with = "de::opt_string")]
    pub imdb: Option<String>,
    /// Long description — only the details endpoint (`t.php`) returns this.
    #[serde(deserialize_with = "de::opt_string")]
    pub descr: Option<String>,
}

/// One file within a torrent, as returned by the file-list endpoint (`f.php`).
///
/// apibay wraps each field in a single-key object (`{"name":{"0":"a.iso"},
/// "size":{"0":"123"}}`); this type unwraps that for you and parses `size`
/// leniently.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TorrentFile {
    /// File path/name within the torrent.
    #[serde(deserialize_with = "de::wrapped_string")]
    pub name: String,
    /// File size in bytes.
    #[serde(deserialize_with = "de::wrapped_u64")]
    pub size: u64,
}

/// Public tracker list embedded into magnet links, mirroring the set the apibay
/// website's JavaScript uses.
const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://tracker.bittor.pw:1337/announce",
    "udp://public.popcorn-tracker.org:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://exodus.desync.com:6969",
    "udp://open.demonii.com:1337/announce",
    "udp://glotorrents.pw:6969/announce",
    "udp://tracker.coppersurfer.tk:6969",
    "udp://torrent.gresille.org:80/announce",
    "udp://p4p.arenabg.com:1337",
    "udp://tracker.internetwarriors.net:1337",
];

impl Torrent {
    /// Whether this is apibay's "no results" sentinel row (`id == 0`, name
    /// `"No results returned"`), which it returns for an empty search.
    /// [`Client::search`](crate::Client::search) filters these out for you.
    pub fn is_empty_sentinel(&self) -> bool {
        self.id == 0 || self.name == "No results returned"
    }

    /// Build a magnet link from this torrent's info-hash and name, with the same
    /// public tracker set the apibay website embeds. Ready to hand to any
    /// torrent client.
    pub fn magnet(&self) -> String {
        let mut s = format!(
            "magnet:?xt=urn:btih:{}&dn={}",
            self.info_hash,
            percent_encode(&self.name),
        );
        for tr in TRACKERS {
            s.push_str("&tr=");
            s.push_str(&percent_encode(tr));
        }
        s
    }

    /// Human-readable category label (e.g. `"Applications > UNIX"`), if the
    /// numeric [`category`](Torrent::category) code is recognised.
    pub fn category_label(&self) -> Option<&'static str> {
        category::category_label(self.category)
    }
}

/// Percent-encode a string for a magnet query value: everything except the
/// RFC 3986 unreserved set (`A-Z a-z 0-9 - _ . ~`) is `%`-escaped.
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

    // q.php shape: every value is a JSON *string*.
    const SEARCH_ROW: &str = r#"{"id":"81462446","name":"Ubuntu","info_hash":"232CD6",
        "leechers":"0","seeders":"40","num_files":"1","size":"8554738","username":"u",
        "added":"1765526528","status":"vip","category":"601","imdb":""}"#;

    // t.php shape: numbers are numbers, nulls present, extra fields, has descr.
    const DETAIL: &str = r#"{"id":81462446,"category":601,"status":"vip","name":"Ubuntu",
        "num_files":1,"size":8554738,"seeders":40,"leechers":0,"username":"u",
        "added":1765526528,"descr":"hello","imdb":null,"language":null,"textlanguage":1,
        "info_hash":"232CD6"}"#;

    #[test]
    fn parses_string_typed_search_row() {
        let t: Torrent = serde_json::from_str(SEARCH_ROW).unwrap();
        assert_eq!(t.id, 81462446);
        assert_eq!(t.seeders, 40);
        assert_eq!(t.size, 8554738);
        assert_eq!(t.imdb, None); // empty string → None
        assert_eq!(t.descr, None); // absent → None
    }

    #[test]
    fn parses_number_typed_detail_row() {
        let t: Torrent = serde_json::from_str(DETAIL).unwrap();
        assert_eq!(t.id, 81462446);
        assert_eq!(t.seeders, 40);
        assert_eq!(t.descr.as_deref(), Some("hello"));
        assert_eq!(t.imdb, None); // null → None
        assert_eq!(t.category_label(), Some("Other > E-books")); // 601
    }

    #[test]
    fn tolerates_api_breakage_without_panicking() {
        // A hypothetical future apibay: `size` becomes a bool, `seeders` is
        // dropped, and a brand-new nested field appears.
        let json = r#"{"id":1,"size":true,"name":"x","brand_new_field":{"a":[1,2]}}"#;
        let t: Torrent = serde_json::from_str(json).unwrap();
        assert_eq!(t.size, 0); // wrong type → default
        assert_eq!(t.seeders, 0); // missing → default
        assert_eq!(t.name, "x"); // the good fields still parse
    }

    #[test]
    fn parses_filelist_wrapper_shape() {
        // f.php wraps each value in a single-key object.
        let json = r#"[{"name":{"0":"a/b.iso"},"size":{"0":"123"}},
                       {"name":{"0":"readme.txt"},"size":{"0":456}}]"#;
        let files: Vec<TorrentFile> = serde_json::from_str(json).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "a/b.iso");
        assert_eq!(files[0].size, 123); // string "123" → 123
        assert_eq!(files[1].name, "readme.txt");
        assert_eq!(files[1].size, 456); // number 456 → 456
    }

    #[test]
    fn detects_no_results_sentinel() {
        let json = r#"{"id":"0","name":"No results returned","info_hash":"0000"}"#;
        let t: Torrent = serde_json::from_str(json).unwrap();
        assert!(t.is_empty_sentinel());
    }

    #[test]
    fn builds_magnet_with_name_and_trackers() {
        let t = Torrent {
            info_hash: "ABCDEF".into(),
            name: "a b/c".into(),
            ..Default::default()
        };
        let m = t.magnet();
        assert!(m.starts_with("magnet:?xt=urn:btih:ABCDEF&dn=a%20b%2Fc"));
        assert!(m.contains("&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337"));
    }
}
