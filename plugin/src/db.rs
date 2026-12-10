//! Schema migrations and small row readers over the plugin's own Postgres schema.

use fliks_plugin_sdk::db::{Param, Rows, Value};

pub const MIGRATIONS: [(&str, &str); 1] = [("0001_init", include_str!("../migrations/0001_init.sql"))];

pub fn text(rows: &Rows, row: usize, col: &str) -> String {
    rows.text(row, col).unwrap_or_default()
}

pub fn opt_text(rows: &Rows, row: usize, col: &str) -> Option<String> {
    rows.text(row, col)
}

pub fn int(rows: &Rows, row: usize, col: &str) -> i64 {
    rows.int(row, col).unwrap_or_default()
}

pub fn opt_int(rows: &Rows, row: usize, col: &str) -> Option<i64> {
    rows.int(row, col)
}

pub fn boolean(rows: &Rows, row: usize, col: &str) -> bool {
    matches!(rows.get(row, col), Some(Value::Boolean(true)))
}

/// A `jsonb` column read as text (`col::text AS col`) or as JSON.
pub fn json(rows: &Rows, row: usize, col: &str) -> serde_json::Value {
    match rows.get(row, col) {
        Some(Value::Text(t) | Value::Json(t)) => serde_json::from_str(t).unwrap_or(serde_json::Value::Null),
        _ => serde_json::Value::Null,
    }
}

pub fn p_json(value: &serde_json::Value) -> Param {
    Param::Json(value.to_string())
}

pub fn p_int(value: i64) -> Param {
    Param::Int(value)
}
