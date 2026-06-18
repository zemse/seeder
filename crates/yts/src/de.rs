//! Lenient field deserializers, so a missing or retyped field degrades to a
//! default instead of failing the whole decode.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn scalar_to_u64(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// `u64` from a number, a numeric string, or anything else (→ `0`).
pub(crate) fn u64_lenient<'de, D>(d: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(scalar_to_u64(&Value::deserialize(d)?))
}

/// `u32` from a number, a numeric string, or anything else (→ `0`).
pub(crate) fn u32_lenient<'de, D>(d: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(scalar_to_u64(&Value::deserialize(d)?).min(u32::MAX as u64) as u32)
}

/// `f32` from a number, a numeric string, or anything else (→ `0.0`).
pub(crate) fn f32_lenient<'de, D>(d: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64().unwrap_or(0.0) as f32,
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    })
}
