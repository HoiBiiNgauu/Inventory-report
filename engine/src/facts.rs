//! Facts manifest + the anti-hallucination verification gate (Part 1).
//!
//! The Skill writes narrative that cites figures as `{{fact.id}}` tokens. The
//! manifest is the only place those values may come from. `verify` fails if the
//! narrative cites an id the engine never produced; `render` substitutes them.

use crate::analytics::{self, ForecastOpts};
use crate::core::{read_text, round6, FactsManifest, Table};
use anyhow::{Context, Result};
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::path::Path;

/// Map of fact id -> value, the minimal view verify/render need.
pub type Values = BTreeMap<String, f64>;

/// Load fact id -> value from a manifest JSON file produced by `facts`.
pub fn load_values(path: &Path) -> Result<Values> {
    let text = read_text(path)?;
    let v: J = serde_json::from_str(&text).context("parsing manifest json")?;
    let mut out = Values::new();
    if let Some(obj) = v.get("facts").and_then(|f| f.as_object()) {
        for (id, fact) in obj {
            if let Some(val) = fact.get("value").and_then(|x| x.as_f64()) {
                out.insert(id.clone(), val);
            }
        }
    }
    Ok(out)
}

/// Run the standard analysis set and consolidate every figure into a manifest.
pub fn build_manifest(
    t: &Table,
    plan: Option<&Table>,
    variance_metric: &str,
    fc: &ForecastOpts,
) -> Result<FactsManifest> {
    let mut m = FactsManifest::default();
    for f in analytics::kpis(t).facts {
        m.insert(f);
    }
    for f in analytics::decompose(t).facts {
        m.insert(f);
    }
    for f in analytics::pareto(t, crate::core::canon::SKU, "issued_qty")?.facts {
        m.insert(f);
    }
    if let Some(p) = plan {
        for f in analytics::variance(t, p, variance_metric)?.facts {
            m.insert(f);
        }
    }
    for f in analytics::forecast(t, fc).facts {
        m.insert(f);
    }
    Ok(m)
}

/// Find all `{{id}}` tokens in text, in order of appearance.
fn cited_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            if let Some(end) = text[i + 2..].find("}}") {
                let id = text[i + 2..i + 2 + end].trim().to_string();
                if !id.is_empty() {
                    ids.push(id);
                }
                i = i + 2 + end + 2;
                continue;
            }
        }
        i += 1;
    }
    ids
}

/// Verify that every `{{id}}` cited in the report exists in the manifest.
/// Returns a report JSON and whether it passed.
pub fn verify(values: &Values, report_text: &str) -> (J, bool) {
    let cited = cited_ids(report_text);
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for id in &cited {
        if values.contains_key(id) {
            if !known.contains(id) {
                known.push(id.clone());
            }
        } else if !unknown.contains(id) {
            unknown.push(id.clone());
        }
    }
    let pass = unknown.is_empty();
    let report = json!({
        "cited_count": cited.len(),
        "distinct_known": known.len(),
        "unknown_citations": unknown,
        "pass": pass,
        "message": if pass {
            "All cited figures are backed by the facts manifest.".to_string()
        } else {
            format!("{} cited figure id(s) are NOT in the manifest (possible fabrication).", unknown.len())
        },
    });
    (report, pass)
}

/// Replace `{{id}}` with the formatted fact value; unknown ids are left as
/// `{{id}}` and listed in the returned warnings.
pub fn render(values: &Values, report_text: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(report_text.len());
    let mut warnings = Vec::new();
    let mut rest = report_text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let raw = &after[..end];
                let id = raw.trim().to_string();
                match values.get(&id) {
                    Some(v) => out.push_str(&format_value(*v)),
                    None => {
                        out.push_str("{{");
                        out.push_str(raw);
                        out.push_str("}}");
                        if !warnings.contains(&id) {
                            warnings.push(id);
                        }
                    }
                }
                rest = &after[end + 2..];
            }
            None => {
                // No closing braces: emit the opener verbatim and stop scanning.
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, warnings)
}

fn format_value(v: f64) -> String {
    let r = round6(v);
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        // Trim trailing zeros for a stable, readable form.
        let s = format!("{:.6}", r);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        s.to_string()
    }
}
