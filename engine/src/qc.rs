//! Quality control: profiling + issue detection (Part 2), feeding the Part 1
//! "is the data trustworthy before we report on it?" gate.

use crate::core::{round6, Table, Value};
use serde_json::{json, Value as J};
use std::collections::HashMap;

/// Build a data-quality report for a table.
pub fn profile(table: &Table) -> J {
    let n = table.nrows();
    let mut col_reports = Vec::new();

    for (i, name) in table.columns.iter().enumerate() {
        let mut nulls = 0usize;
        let mut ints = 0usize;
        let mut floats = 0usize;
        let mut texts = 0usize;
        let mut nums: Vec<f64> = Vec::new();
        let mut distinct: HashMap<String, usize> = HashMap::new();

        for row in &table.rows {
            match row.get(i) {
                Some(Value::Null) | None => nulls += 1,
                Some(v @ Value::Int(_)) => {
                    ints += 1;
                    nums.push(v.as_f64().unwrap());
                    *distinct.entry(v.key()).or_insert(0) += 1;
                }
                Some(v @ Value::Float(_)) => {
                    floats += 1;
                    nums.push(v.as_f64().unwrap());
                    *distinct.entry(v.key()).or_insert(0) += 1;
                }
                Some(v @ Value::Text(_)) => {
                    texts += 1;
                    *distinct.entry(v.key()).or_insert(0) += 1;
                }
            }
        }

        // Mixed-type signal: a column that is mostly numeric but has stray text
        // (or vice versa) is suspicious ("sai kiểu" in the brief).
        let numeric = ints + floats;
        let mixed_type = numeric > 0 && texts > 0;

        // Outliers via IQR on numeric columns.
        let (q1, q3, outliers) = iqr_outliers(&nums);

        col_reports.push(json!({
            "name": name,
            "null_count": nulls,
            "null_pct": pct(nulls, n),
            "distinct": distinct.len(),
            "type_counts": { "int": ints, "float": floats, "text": texts },
            "mixed_type": mixed_type,
            "numeric_summary": numeric_summary(&nums, q1, q3),
            "outlier_count": outliers,
        }));
    }

    // Full-row duplicates.
    let dups = duplicate_rows(table);

    json!({
        "rows": n,
        "columns": table.columns.len(),
        "duplicate_rows": dups,
        "column_quality": col_reports,
    })
}

fn pct(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        round6(part as f64 * 100.0 / whole as f64)
    }
}

fn numeric_summary(nums: &[f64], q1: f64, q3: f64) -> J {
    if nums.is_empty() {
        return J::Null;
    }
    let mut sorted = nums.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min = sorted[0];
    let max = *sorted.last().unwrap();
    let sum: f64 = sorted.iter().sum();
    let mean = sum / sorted.len() as f64;
    json!({
        "min": round6(min),
        "max": round6(max),
        "mean": round6(mean),
        "q1": round6(q1),
        "q3": round6(q3),
        "negative_count": sorted.iter().filter(|x| **x < 0.0).count(),
    })
}

/// Quartiles and the 1.5 x IQR fences of a numeric column.
pub(crate) struct Fences {
    pub q1: f64,
    pub q3: f64,
    lo: f64,
    hi: f64,
}

impl Fences {
    /// True when `x` lies outside the fences: the one outlier rule the profile
    /// counts and the GUI drill-down lists.
    pub fn is_outlier(&self, x: f64) -> bool {
        x < self.lo || x > self.hi
    }
}

/// The fences, or `None` below 4 values (too few to call anything an outlier).
pub(crate) fn iqr_fences(nums: &[f64]) -> Option<Fences> {
    if nums.len() < 4 {
        return None;
    }
    let mut sorted = nums.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q1 = quantile(&sorted, 0.25);
    let q3 = quantile(&sorted, 0.75);
    let iqr = q3 - q1;
    Some(Fences {
        q1,
        q3,
        lo: q1 - 1.5 * iqr,
        hi: q3 + 1.5 * iqr,
    })
}

/// Returns (q1, q3, number of IQR outliers).
fn iqr_outliers(nums: &[f64]) -> (f64, f64, usize) {
    match iqr_fences(nums) {
        None => (0.0, 0.0, 0),
        Some(f) => {
            let outliers = nums.iter().filter(|x| f.is_outlier(**x)).count();
            (f.q1, f.q3, outliers)
        }
    }
}

/// Linear-interpolation quantile on a pre-sorted slice.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = pos - lo as f64;
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    }
}

/// The identity of a whole row: two rows with the same key are duplicates.
pub(crate) fn row_key(row: &[Value]) -> String {
    row.iter()
        .map(|v| v.key())
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

fn duplicate_rows(table: &Table) -> usize {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut dups = 0usize;
    for row in &table.rows {
        let key = row_key(row);
        let c = seen.entry(key).or_insert(0);
        if *c >= 1 {
            dups += 1;
        }
        *c += 1;
    }
    dups
}
