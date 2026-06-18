//! A small stig-inspired filter expression language for `ls --filter`.
//!
//! Grammar (flat, left-associative, `&` binds same as `|` — evaluated
//! left-to-right):
//!
//! ```text
//! expr   := cond ( (& | \|) cond )*
//! cond   := field op value
//! field  := name | state | size | progress | down | up | seeds | peers | ratio
//! op      := > | < | >= | <= | = | != | ~        (~ = substring, name/state only)
//! value  := number | size (1G) | rate (2M) | percent (50) | word
//! ```
//!
//! Examples: `seeds>5 & ratio<1`, `name~drone`, `size>1G`, `state=seeding`.

use anyhow::{anyhow, bail, Result};

use crate::protocol::{TorrentState, TorrentSummary};
use crate::util::parse_size_bytes;

/// A parsed filter: a sequence of conditions joined by boolean connectors.
pub struct Filter {
    first: Cond,
    rest: Vec<(Conn, Cond)>,
}

#[derive(Clone, Copy)]
enum Conn {
    And,
    Or,
}

struct Cond {
    field: String,
    op: Op,
    value: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Gt,
    Lt,
    Ge,
    Le,
    Eq,
    Ne,
    Contains,
}

impl Filter {
    /// Parse a filter expression.
    pub fn parse(expr: &str) -> Result<Self> {
        // Split into condition tokens and connectors, top-level only (no parens).
        let mut conds = Vec::new();
        let mut conns = Vec::new();
        let mut buf = String::new();
        for ch in expr.chars() {
            match ch {
                '&' => {
                    conds.push(parse_cond(&buf)?);
                    conns.push(Conn::And);
                    buf.clear();
                }
                '|' => {
                    conds.push(parse_cond(&buf)?);
                    conns.push(Conn::Or);
                    buf.clear();
                }
                _ => buf.push(ch),
            }
        }
        conds.push(parse_cond(&buf)?);

        let mut it = conds.into_iter();
        let first = it.next().ok_or_else(|| anyhow!("empty filter"))?;
        let rest = conns.into_iter().zip(it).collect();
        Ok(Self { first, rest })
    }

    /// Evaluate the filter against a torrent.
    pub fn matches(&self, t: &TorrentSummary) -> bool {
        let mut acc = self.first.eval(t);
        for (conn, cond) in &self.rest {
            let v = cond.eval(t);
            acc = match conn {
                Conn::And => acc && v,
                Conn::Or => acc || v,
            };
        }
        acc
    }
}

fn parse_cond(s: &str) -> Result<Cond> {
    let s = s.trim();
    if s.is_empty() {
        bail!("empty condition");
    }
    // Longest operators first so `>=` isn't read as `>`.
    for (sym, op) in [
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("!=", Op::Ne),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("=", Op::Eq),
        ("~", Op::Contains),
    ] {
        if let Some(i) = s.find(sym) {
            let field = s[..i].trim().to_ascii_lowercase();
            let value = s[i + sym.len()..].trim().to_string();
            if field.is_empty() || value.is_empty() {
                bail!("malformed condition: {s:?}");
            }
            return Ok(Cond { field, op, value });
        }
    }
    bail!("no operator in condition: {s:?} (use > < >= <= = != ~)")
}

impl Cond {
    fn eval(&self, t: &TorrentSummary) -> bool {
        match self.field.as_str() {
            "name" => self.cmp_str(&t.name),
            "state" => self.cmp_str(state_word(t.state)),
            "size" => self.cmp_num(t.size_bytes as f64, parse_size_bytes(&self.value)),
            "progress" => self.cmp_num(t.progress * 100.0, self.value.parse().ok()),
            "down" => self.cmp_num(t.down_bps as f64, parse_size_bytes(&self.value)),
            "up" => self.cmp_num(t.up_bps as f64, parse_size_bytes(&self.value)),
            "seeds" => self.cmp_num(t.seeds.connected as f64, self.value.parse().ok()),
            "peers" => self.cmp_num(t.peers.connected as f64, self.value.parse().ok()),
            "ratio" => {
                let r = if t.downloaded_bytes == 0 {
                    0.0
                } else {
                    t.uploaded_bytes as f64 / t.downloaded_bytes as f64
                };
                self.cmp_num(r, self.value.parse().ok())
            }
            _ => false, // unknown field never matches
        }
    }

    fn cmp_str(&self, actual: &str) -> bool {
        let a = actual.to_ascii_lowercase();
        let v = self.value.to_ascii_lowercase();
        match self.op {
            Op::Contains => a.contains(&v),
            Op::Eq => a == v,
            Op::Ne => a != v,
            _ => false, // ordering ops don't apply to strings
        }
    }

    fn cmp_num(&self, actual: f64, parsed: Option<u64>) -> bool {
        // Accept either a unit-suffixed value (size/rate) or a bare number.
        let want = parsed
            .map(|v| v as f64)
            .or_else(|| self.value.parse::<f64>().ok());
        let Some(want) = want else {
            return false;
        };
        match self.op {
            Op::Gt => actual > want,
            Op::Lt => actual < want,
            Op::Ge => actual >= want,
            Op::Le => actual <= want,
            Op::Eq => (actual - want).abs() < f64::EPSILON.max(want.abs() * 1e-9),
            Op::Ne => (actual - want).abs() >= f64::EPSILON,
            Op::Contains => false,
        }
    }
}

fn state_word(s: TorrentState) -> &'static str {
    match s {
        TorrentState::Initializing => "initializing",
        TorrentState::Downloading => "downloading",
        TorrentState::Seeding => "seeding",
        TorrentState::Paused => "paused",
        TorrentState::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PeerCount;

    fn t(
        name: &str,
        state: TorrentState,
        size: u64,
        prog: f64,
        seeds: u32,
        up: u64,
        down: u64,
    ) -> TorrentSummary {
        TorrentSummary {
            id: 1,
            info_hash: "x".into(),
            name: name.into(),
            size_bytes: size,
            progress: prog,
            state,
            down_bps: 0,
            up_bps: 0,
            seeds: PeerCount {
                connected: seeds,
                total: seeds,
            },
            peers: PeerCount::default(),
            eta_secs: None,
            downloaded_bytes: down,
            fetched_bytes: down,
            uploaded_bytes: up,
            error: None,
            data_path: String::new(),
        }
    }

    #[test]
    fn name_contains() {
        let f = Filter::parse("name~drone").unwrap();
        assert!(f.matches(&t("drone-shots", TorrentState::Seeding, 0, 1.0, 0, 0, 0)));
        assert!(!f.matches(&t("photos", TorrentState::Seeding, 0, 1.0, 0, 0, 0)));
    }

    #[test]
    fn size_with_unit() {
        let f = Filter::parse("size>1G").unwrap();
        assert!(f.matches(&t(
            "a",
            TorrentState::Seeding,
            2 * 1024 * 1024 * 1024,
            1.0,
            0,
            0,
            0
        )));
        assert!(!f.matches(&t(
            "b",
            TorrentState::Seeding,
            500 * 1024 * 1024,
            1.0,
            0,
            0,
            0
        )));
    }

    #[test]
    fn and_combination() {
        let f = Filter::parse("seeds>5 & ratio<1").unwrap();
        // seeds=10, up=1, down=10 → ratio 0.1 → matches
        assert!(f.matches(&t("a", TorrentState::Seeding, 0, 1.0, 10, 1, 10)));
        // seeds=2 → fails
        assert!(!f.matches(&t("b", TorrentState::Seeding, 0, 1.0, 2, 1, 10)));
    }

    #[test]
    fn or_combination_and_state() {
        let f = Filter::parse("state=paused | progress=100").unwrap();
        assert!(f.matches(&t("a", TorrentState::Paused, 0, 0.2, 0, 0, 0)));
        assert!(f.matches(&t("b", TorrentState::Seeding, 0, 1.0, 0, 0, 0)));
        assert!(!f.matches(&t("c", TorrentState::Downloading, 0, 0.5, 0, 0, 0)));
    }

    #[test]
    fn bad_expressions_error() {
        assert!(Filter::parse("").is_err());
        assert!(Filter::parse("nonsense").is_err());
        assert!(Filter::parse("size>").is_err());
    }
}
