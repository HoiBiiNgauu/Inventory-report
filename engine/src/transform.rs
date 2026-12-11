//! Transform: normalize a source to the canonical schema, merge multiple
//! canonical tables, and aggregate by dimensions (Part 2).

use crate::core::{canon, read_text, round2, round6, Table, Value};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::path::Path;

/// Mapping file describing how one source maps onto the canonical schema.
#[derive(Debug, Deserialize)]
pub struct NormalizeMap {
    /// input_column -> canonical_column
    pub columns: BTreeMap<String, String>,
    /// canonical_column -> constant literal (e.g. warehouse that the file omits)
    #[serde(default)]
    pub constants: BTreeMap<String, String>,
    /// INPUT column name that holds the unit of measure.
    #[serde(default)]
    pub unit_column: Option<String>,
    /// unit token (lowercased) -> factor to canonical unit (pcs), e.g. box=12.
    #[serde(default)]
    pub unit_map: BTreeMap<String, f64>,
    /// CANONICAL quantity columns to multiply by the unit factor.
    #[serde(default)]
    pub quantity_columns: Vec<String>,
    /// CANONICAL cost column to divide by the unit factor (default unit_cost).
    #[serde(default)]
    pub cost_column: Option<String>,
    /// CANONICAL category column to canonicalize (default category).
    #[serde(default)]
    pub category_column: Option<String>,
    /// raw category (lowercased) -> canonical label.
    #[serde(default)]
    pub category_map: BTreeMap<String, String>,
}

pub fn load_map(path: &Path) -> Result<NormalizeMap> {
    let text = read_text(path)?;
    let m: NormalizeMap = serde_json::from_str(&text).context("parsing normalize map")?;
    Ok(m)
}

/// Normalize a raw source table to the canonical schema using a map.
pub fn normalize(src: &Table, map: &NormalizeMap) -> Result<Table> {
    let mut out = Table::new(canon::ALL.iter().map(|s| s.to_string()).collect());
    let cost_col = map
        .cost_column
        .clone()
        .unwrap_or_else(|| canon::UNIT_COST.to_string());
    let cat_col = map
        .category_column
        .clone()
        .unwrap_or_else(|| canon::CATEGORY.to_string());

    for in_row in &src.rows {
        // canonical_name -> Value
        let mut rec: BTreeMap<String, Value> = BTreeMap::new();

        // 1) rename input columns to canonical.
        for (in_col, canon_col) in &map.columns {
            if let Some(idx) = src.col_index(in_col) {
                if let Some(v) = in_row.get(idx) {
                    rec.insert(canon_col.clone(), v.clone());
                }
            }
        }
        // 2) constants fill.
        for (canon_col, lit) in &map.constants {
            rec.entry(canon_col.clone())
                .or_insert_with(|| Value::parse(lit));
        }

        // 3) unit factor.
        let factor = match &map.unit_column {
            Some(uc) => {
                let raw = src
                    .col_index(uc)
                    .and_then(|i| in_row.get(i))
                    .map(|v| v.key().to_ascii_lowercase())
                    .unwrap_or_default();
                *map.unit_map.get(&raw).unwrap_or(&1.0)
            }
            None => 1.0,
        };

        // 4) scale quantities, 5) scale cost.
        if factor != 1.0 {
            for q in &map.quantity_columns {
                if let Some(v) = rec.get(q) {
                    if let Some(n) = v.as_f64() {
                        rec.insert(q.clone(), Value::Float(round6(n * factor)));
                    }
                }
            }
            if let Some(v) = rec.get(&cost_col) {
                if let Some(n) = v.as_f64() {
                    rec.insert(cost_col.clone(), Value::Float(round2(n / factor)));
                }
            }
        }

        // 6) category canonicalization.
        if let Some(v) = rec.get(&cat_col) {
            let raw = v.key();
            let low = raw.to_ascii_lowercase();
            if let Some(canonical) = map.category_map.get(&low) {
                rec.insert(cat_col.clone(), Value::Text(canonical.clone()));
            }
        }

        // 7) period normalization.
        if let Some(v) = rec.get(canon::PERIOD) {
            let p = normalize_period(&v.key());
            rec.insert(canon::PERIOD.to_string(), Value::Text(p));
        }

        // 8) emit in canonical order.
        let row: Vec<Value> = canon::ALL
            .iter()
            .map(|c| rec.get(*c).cloned().unwrap_or(Value::Null))
            .collect();
        out.rows.push(row);
    }
    Ok(out)
}

/// Normalize assorted period formats to "YYYY-MM".
pub fn normalize_period(raw: &str) -> String {
    let t = raw.trim();
    // YYYY-MM or YYYY-MM-DD
    if t.len() >= 7 && t.as_bytes().get(4) == Some(&b'-') {
        let (y, rest) = t.split_at(4);
        let m: String = rest.trim_start_matches('-').chars().take(2).collect();
        if y.chars().all(|c| c.is_ascii_digit()) && m.chars().all(|c| c.is_ascii_digit()) {
            return format!("{}-{:0>2}", y, m);
        }
    }
    // MM/YYYY  or  YYYY/MM
    if let Some((a, b)) = t.split_once('/') {
        let a = a.trim();
        let b = b.trim();
        if a.len() == 4 && a.chars().all(|c| c.is_ascii_digit()) {
            return format!("{}-{:0>2}", a, b);
        }
        if b.len() == 4 && b.chars().all(|c| c.is_ascii_digit()) {
            return format!("{}-{:0>2}", b, a);
        }
    }
    t.to_string()
}

/// Merge canonical tables (already in canonical schema) into one.
pub fn merge(tables: &[Table], dedup: bool) -> Table {
    let cols: Vec<String> = canon::ALL.iter().map(|s| s.to_string()).collect();
    let mut out = Table::new(cols.clone());
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for t in tables {
        for row in &t.rows {
            // Align to canonical order (tables may carry columns differently).
            let aligned: Vec<Value> = canon::ALL
                .iter()
                .map(|c| t.get(row, c).cloned().unwrap_or(Value::Null))
                .collect();
            if dedup {
                let key = aligned
                    .iter()
                    .map(|v| v.key())
                    .collect::<Vec<_>>()
                    .join("\u{1f}");
                if !seen.insert(key) {
                    continue;
                }
            }
            out.rows.push(aligned);
        }
    }
    out
}

/// Per-row derived economics used by aggregation and analytics.
pub struct RowEcon {
    pub opening_qty: f64,
    pub received_qty: f64,
    pub issued_qty: f64,
    pub closing_qty: f64,
    pub open_value: f64,
    pub close_value: f64,
    pub cogs: f64,
}

pub fn row_econ(t: &Table, row: &[Value]) -> RowEcon {
    let opening_qty = t.num(row, canon::OPENING_QTY);
    let received_qty = t.num(row, canon::RECEIVED_QTY);
    let issued_qty = t.num(row, canon::ISSUED_QTY);
    let closing_qty = t.num(row, canon::CLOSING_QTY);
    let cost = t.num(row, canon::UNIT_COST);
    RowEcon {
        opening_qty,
        received_qty,
        issued_qty,
        closing_qty,
        open_value: opening_qty * cost,
        close_value: closing_qty * cost,
        cogs: issued_qty * cost,
    }
}

/// Aggregate canonical rows by the given dimension columns.
pub fn aggregate(t: &Table, by: &[String]) -> Result<Table> {
    for d in by {
        t.require(d)?;
    }
    // group key -> accumulator
    #[derive(Default, Clone)]
    struct Acc {
        dims: Vec<String>,
        opening: f64,
        received: f64,
        issued: f64,
        closing: f64,
        open_value: f64,
        close_value: f64,
        cogs: f64,
        lines: usize,
    }
    let mut groups: BTreeMap<String, Acc> = BTreeMap::new();
    for row in &t.rows {
        let dims: Vec<String> = by.iter().map(|d| t.text(row, d)).collect();
        let key = dims.join("\u{1f}");
        let e = row_econ(t, row);
        let acc = groups.entry(key).or_default();
        if acc.lines == 0 {
            acc.dims = dims;
        }
        acc.opening += e.opening_qty;
        acc.received += e.received_qty;
        acc.issued += e.issued_qty;
        acc.closing += e.closing_qty;
        acc.open_value += e.open_value;
        acc.close_value += e.close_value;
        acc.cogs += e.cogs;
        acc.lines += 1;
    }

    let mut cols: Vec<String> = by.to_vec();
    cols.extend(
        [
            "opening_qty",
            "received_qty",
            "issued_qty",
            "closing_qty",
            "inventory_value",
            "cogs",
            "avg_inventory_value",
            "turnover",
            "days_of_supply",
            "lines",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    let mut out = Table::new(cols);
    for (_k, a) in groups {
        let avg_inv_value = (a.open_value + a.close_value) / 2.0;
        let turnover = if avg_inv_value > 0.0 {
            a.cogs / avg_inv_value
        } else {
            0.0
        };
        let avg_qty = (a.opening + a.closing) / 2.0;
        let days_of_supply = if a.issued > 0.0 {
            30.0 * avg_qty / a.issued
        } else {
            0.0
        };
        let mut row: Vec<Value> = a.dims.iter().map(|d| Value::Text(d.clone())).collect();
        row.push(Value::Float(round6(a.opening)));
        row.push(Value::Float(round6(a.received)));
        row.push(Value::Float(round6(a.issued)));
        row.push(Value::Float(round6(a.closing)));
        row.push(Value::Float(round2(a.close_value)));
        row.push(Value::Float(round2(a.cogs)));
        row.push(Value::Float(round2(avg_inv_value)));
        row.push(Value::Float(round6(turnover)));
        row.push(Value::Float(round6(days_of_supply)));
        row.push(Value::Int(a.lines as i64));
        out.rows.push(row);
    }
    Ok(out)
}

/// Read a canonical records JSON file into a Table.
pub fn read_canonical(path: &Path) -> Result<Table> {
    let text = read_text(path)?;
    let v: J = serde_json::from_str(&text).context("parsing canonical json")?;
    Table::from_records(&v)
}

/// Helper used by the CLI to echo an aggregate as records plus a tiny header.
pub fn aggregate_report(t: &Table, by: &[String]) -> Result<J> {
    let agg = aggregate(t, by)?;
    Ok(json!({
        "group_by": by,
        "groups": agg.nrows(),
        "rows": agg.to_records(),
    }))
}

#[cfg(test)]
mod tests {
    use super::normalize_period;

    #[test]
    fn period_formats() {
        assert_eq!(normalize_period("2026-08"), "2026-08");
        assert_eq!(normalize_period("2026-08-15"), "2026-08");
        assert_eq!(normalize_period("08/2026"), "2026-08");
        assert_eq!(normalize_period("2026/08"), "2026-08");
        assert_eq!(normalize_period("8/2026"), "2026-08");
    }
}
