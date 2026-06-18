//! Lenient field deserializers.
//!
//! apibay is inconsistent: `q.php` returns numbers as strings, `t.php` returns
//! them as numbers, fields appear and disappear between deployments, and values
//! can be `null`. These helpers turn that variance into best-effort values
//! rather than hard errors, so an upstream change degrades to a default instead
//! of failing the decode.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// `u64` from a JSON number, a numeric string, or anything else (→ `0`).
///
/// Handles apibay returning `"40"` (search) and `40` (details) for the same
/// field, plus empty strings, `null`, floats, and types it has no business
/// using — none of which should blow up a whole response.
pub(crate) fn u64_lenient<'de, D>(d: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

/// `Option<String>` where `null`, a missing value, and empty/whitespace all map
/// to `None`. A bare number is stringified (apibay occasionally does this).
pub(crate) fn opt_string<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Value::deserialize(d)? {
        Value::String(s) if !s.trim().is_empty() => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}
