//! Ingest: read CSV / JSON / XLSX into a generic `Table`, and report its structure.
//! This is "connect & check table structure from multiple source formats" (Part 2).

use crate::core::{read_text, Table, Value};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value as J};
use std::path::Path;

/// Detect format by extension and load into a `Table`.
pub fn load(path: &Path) -> Result<Table> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "csv" | "txt" => load_csv(path),
        "json" => load_json(path),
        #[cfg(feature = "xlsx")]
        "xlsx" | "xls" | "xlsm" => load_xlsx(path),
        #[cfg(not(feature = "xlsx"))]
        "xlsx" | "xls" | "xlsm" => bail!(
            "xlsx support is a build feature; rebuild with `--features xlsx` (needs a full toolchain)"
        ),
        other => bail!("unsupported source format: .{}", other),
    }
}

fn load_csv(path: &Path) -> Result<Table> {
    let text = read_text(path)?;
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers = rdr
        .headers()
        .context("reading csv headers")?
        .iter()
        .map(|h| h.trim().to_string())
        .collect::<Vec<_>>();
    let mut table = Table::new(headers.clone());
    for rec in rdr.records() {
        let rec = rec.context("reading csv row")?;
        let mut row = Vec::with_capacity(headers.len());
        for i in 0..headers.len() {
            row.push(Value::parse(rec.get(i).unwrap_or("")));
        }
        table.rows.push(row);
    }
    Ok(table)
}

fn load_json(path: &Path) -> Result<Table> {
    let text = read_text(path)?;
    let parsed: J = serde_json::from_str(&text).context("parsing json")?;
    let arr = match parsed {
        J::Array(a) => a,
        J::Object(ref o) => {
            // Allow {"records":[...]} wrapper.
            if let Some(J::Array(a)) = o.get("records") {
                a.clone()
            } else {
                bail!("json must be an array of objects, or {{\"records\": [...]}}");
            }
        }
        _ => bail!("json must be an array of objects"),
    };
    // Union of keys across records, preserving first-seen order.
    let mut columns: Vec<String> = Vec::new();
    for item in &arr {
        if let J::Object(o) = item {
            for k in o.keys() {
                if !columns.contains(k) {
                    columns.push(k.clone());
                }
            }
        }
    }
    let mut table = Table::new(columns.clone());
    for item in &arr {
        let obj = match item {
            J::Object(o) => o,
            _ => bail!("json array must contain only objects"),
        };
        let mut row = Vec::with_capacity(columns.len());
        for c in &columns {
            let cell = match obj.get(c) {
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

#[cfg(feature = "xlsx")]
fn load_xlsx(path: &Path) -> Result<Table> {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb =
        open_workbook_auto(path).with_context(|| format!("opening workbook {}", path.display()))?;
    let sheet_name = wb
        .sheet_names()
        .first()
        .cloned()
        .context("workbook has no sheets")?;
    let range = wb
        .worksheet_range(&sheet_name)
        .with_context(|| format!("reading sheet {}", sheet_name))?;
    let mut iter = range.rows();
    let header_row = iter.next().context("worksheet is empty")?;
    let headers: Vec<String> = header_row
        .iter()
        .map(|c| c.to_string().trim().to_string())
        .collect();
    let mut table = Table::new(headers.clone());
    for r in iter {
        let mut row = Vec::with_capacity(headers.len());
        for i in 0..headers.len() {
            let cell = r.get(i);
            let v = match cell {
                None | Some(Data::Empty) => Value::Null,
                Some(Data::Int(i)) => Value::Int(*i),
                Some(Data::Float(f)) => {
                    if f.fract() == 0.0 {
                        Value::Int(*f as i64)
                    } else {
                        Value::Float(*f)
                    }
                }
                Some(Data::String(s)) => Value::parse(s),
                Some(Data::Bool(b)) => Value::Text(b.to_string()),
                Some(Data::DateTime(dt)) => Value::Text(dt.to_string()),
                Some(other) => Value::parse(&other.to_string()),
            };
            row.push(v);
        }
        table.rows.push(row);
    }
    Ok(table)
}

/// Produce a structure report: columns, inferred types, sample, row count.
pub fn structure_report(path: &Path, table: &Table) -> J {
    let mut cols = Vec::new();
    for (i, name) in table.columns.iter().enumerate() {
        let mut n_int = 0usize;
        let mut n_float = 0usize;
        let mut n_text = 0usize;
        let mut n_null = 0usize;
        let mut sample: Vec<J> = Vec::new();
        for row in &table.rows {
            match row.get(i) {
                Some(Value::Int(_)) => n_int += 1,
                Some(Value::Float(_)) => n_float += 1,
                Some(Value::Text(_)) => n_text += 1,
                _ => n_null += 1,
            }
            if sample.len() < 3 {
                if let Some(v) = row.get(i) {
                    if !v.is_null() {
                        sample.push(v.to_json());
                    }
                }
            }
        }
        let inferred = if n_text > 0 {
            "text"
        } else if n_float > 0 {
            "float"
        } else if n_int > 0 {
            "int"
        } else {
            "null"
        };
        cols.push(json!({
            "name": name,
            "inferred_type": inferred,
            "counts": { "int": n_int, "float": n_float, "text": n_text, "null": n_null },
            "sample": sample,
        }));
    }
    json!({
        "source": path.display().to_string(),
        "rows": table.nrows(),
        "columns": cols,
    })
}
