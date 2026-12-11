//! Core data model for the inventory engine.
//!
//! Everything here is deliberately small and hand-written so a data engineer can
//! read exactly how every value is produced. No hidden dataframe magic.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value as J};
use std::collections::BTreeMap;
use std::path::Path;

/// Read a text file, tolerating a leading UTF-8 BOM (common on Windows exports).
pub fn read_text(path: &Path) -> Result<String> {
    let s = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(s.strip_prefix('\u{feff}')
        .map(|x| x.to_string())
        .unwrap_or(s))
}

/// A single table cell. Kept tiny on purpose.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
}

impl Value {
    /// Parse a raw string from a source file into the most specific type.
    /// Empty / whitespace-only / common null tokens become `Null`.
    pub fn parse(raw: &str) -> Value {
        let t = raw.trim();
        if t.is_empty() {
            return Value::Null;
        }
        let low = t.to_ascii_lowercase();
        if matches!(low.as_str(), "null" | "na" | "n/a" | "none" | "-" | "nan") {
            return Value::Null;
        }
        if let Ok(i) = t.parse::<i64>() {
            return Value::Int(i);
        }
        // Accept "1,234.5" style thousands separators and trailing %.
        let cleaned = t.replace(',', "");
        if let Ok(f) = cleaned.parse::<f64>() {
            if f.is_finite() {
                return Value::Float(f);
            }
        }
        Value::Text(t.to_string())
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// A stable string form used for grouping keys and category normalization.
    pub fn key(&self) -> String {
        match self {
            Value::Null => String::from(""),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format!("{}", round6(*f)),
            Value::Text(s) => s.clone(),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn to_json(&self) -> J {
        match self {
            Value::Null => J::Null,
            Value::Int(i) => json!(*i),
            Value::Float(f) => json!(round6(*f)),
            Value::Text(s) => json!(s),
        }
    }
}

/// Round to 6 decimals to keep JSON output byte-stable across runs/platforms.
pub fn round6(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    (x * 1_000_000.0).round() / 1_000_000.0
}

/// Round money to 2 decimals.
pub fn round2(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    (x * 100.0).round() / 100.0
}

/// A simple in-memory table: named columns + rows.
#[derive(Clone, Debug)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

impl Table {
    pub fn new(columns: Vec<String>) -> Table {
        Table {
            columns,
            rows: Vec::new(),
        }
    }

    pub fn col_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name)
    }

    pub fn require(&self, name: &str) -> Result<usize> {
        match self.col_index(name) {
            Some(i) => Ok(i),
            None => bail!(
                "required column `{}` not found; available: {:?}",
                name,
                self.columns
            ),
        }
    }

    pub fn get<'a>(&self, row: &'a [Value], name: &str) -> Option<&'a Value> {
        self.col_index(name).and_then(|i| row.get(i))
    }

    pub fn nrows(&self) -> usize {
        self.rows.len()
    }

    /// Numeric value at (row, column name), defaulting to 0.0 when missing/non-numeric.
    pub fn num(&self, row: &[Value], name: &str) -> f64 {
        self.col_index(name)
            .and_then(|i| row.get(i))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    }

    /// Text value at (row, column name), defaulting to "".
    pub fn text(&self, row: &[Value], name: &str) -> String {
        self.col_index(name)
            .and_then(|i| row.get(i))
            .map(|v| v.key())
            .unwrap_or_default()
    }

    /// Build a table from a JSON array of objects (union of keys, first-seen order).
    pub fn from_records(v: &J) -> Result<Table> {
        let arr = match v {
            J::Array(a) => a,
            _ => bail!("expected a JSON array of records"),
        };
        let mut columns: Vec<String> = Vec::new();
        for item in arr {
            if let J::Object(o) = item {
                for k in o.keys() {
                    if !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
        }
        let mut table = Table::new(columns.clone());
        for item in arr {
            let o = match item {
                J::Object(o) => o,
                _ => bail!("record array must contain only objects"),
            };
            let mut row = Vec::with_capacity(columns.len());
            for c in &columns {
                let cell = match o.get(c) {
                    None | Some(J::Null) => Value::Null,
                    Some(J::Bool(b)) => Value::Text(b.to_string()),
                    Some(J::Number(n)) => {
                        if let Some(i) = n.as_i64() {
                            Value::Int(i)
                        } else {
                            Value::Float(n.as_f64().unwrap_or(0.0))
                        }
                    }
                    Some(J::String(s)) => Value::parse(s),
                    Some(other) => Value::Text(other.to_string()),
                };
                row.push(cell);
            }
            table.rows.push(row);
        }
        Ok(table)
    }

    /// Emit the whole table as a JSON array of objects (records).
    pub fn to_records(&self) -> J {
        let mut out = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let mut obj = Map::new();
            for (i, col) in self.columns.iter().enumerate() {
                let v = row.get(i).cloned().unwrap_or(Value::Null);
                obj.insert(col.clone(), v.to_json());
            }
            out.push(J::Object(obj));
        }
        J::Array(out)
    }
}

/// Provenance attached to every computed figure, so a report can cite it and a
/// verification step can confirm it exists. This is the anti-hallucination spine.
#[derive(Clone, Debug)]
pub struct Provenance {
    /// Which engine step produced it, e.g. "aggregate", "forecast".
    pub step: String,
    /// Human-readable formula, e.g. "turnover = issued_qty / avg_inventory_qty".
    pub formula: String,
    /// How many source rows fed this figure.
    pub source_rows: usize,
    /// Optional free-form scope, e.g. "category=Beverage, period=2026-10".
    pub scope: String,
}

impl Provenance {
    pub fn to_json(&self) -> J {
        json!({
            "step": self.step,
            "formula": self.formula,
            "source_rows": self.source_rows,
            "scope": self.scope,
        })
    }
}

/// One verifiable number. `id` is what a report cites, e.g. `kpi.total_inventory_value`.
#[derive(Clone, Debug)]
pub struct Fact {
    pub id: String,
    pub label: String,
    pub value: f64,
    pub unit: String,
    pub provenance: Provenance,
}

impl Fact {
    pub fn to_json(&self) -> J {
        json!({
            "id": self.id,
            "label": self.label,
            "value": round6(self.value),
            "unit": self.unit,
            "provenance": self.provenance.to_json(),
        })
    }
}

/// The consolidated manifest the Skill treats as the single source of truth.
#[derive(Clone, Debug, Default)]
pub struct FactsManifest {
    pub facts: BTreeMap<String, Fact>,
}

impl FactsManifest {
    pub fn insert(&mut self, fact: Fact) {
        self.facts.insert(fact.id.clone(), fact);
    }

    pub fn to_json(&self) -> J {
        // BTreeMap keeps keys sorted => stable output.
        let mut obj = Map::new();
        for (k, f) in &self.facts {
            obj.insert(k.clone(), f.to_json());
        }
        json!({ "facts": J::Object(obj), "count": self.facts.len() })
    }

    /// Minimal id -> value view, for the verify/render gate (used in tests).
    #[allow(dead_code)]
    pub fn values(&self) -> BTreeMap<String, f64> {
        self.facts
            .iter()
            .map(|(k, f)| (k.clone(), round6(f.value)))
            .collect()
    }
}

/// Canonical column names used after `normalize` + `merge`.
pub mod canon {
    pub const PERIOD: &str = "period";
    pub const SKU: &str = "sku";
    pub const SKU_NAME: &str = "sku_name";
    pub const CATEGORY: &str = "category";
    pub const WAREHOUSE: &str = "warehouse";
    pub const SUPPLIER: &str = "supplier";
    pub const OPENING_QTY: &str = "opening_qty";
    pub const RECEIVED_QTY: &str = "received_qty";
    pub const ISSUED_QTY: &str = "issued_qty";
    pub const CLOSING_QTY: &str = "closing_qty";
    pub const UNIT_COST: &str = "unit_cost";

    /// All canonical columns, in order.
    pub const ALL: &[&str] = &[
        PERIOD,
        SKU,
        SKU_NAME,
        CATEGORY,
        WAREHOUSE,
        SUPPLIER,
        OPENING_QTY,
        RECEIVED_QTY,
        ISSUED_QTY,
        CLOSING_QTY,
        UNIT_COST,
    ];
}
