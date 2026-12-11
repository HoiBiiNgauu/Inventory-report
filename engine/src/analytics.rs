//! Analytics: the diagnostic + predictive layer (Part 3).
//! Every public function returns verifiable `Fact`s plus a human-readable detail
//! blob, so the same numbers power both the `facts` manifest and ad-hoc commands.

use crate::core::{canon, round2, round6, Fact, Provenance, Table};
use crate::transform::row_econ;
use anyhow::Result;
use serde_json::{json, Value as J};
use std::collections::{BTreeMap, BTreeSet};

pub struct Analysis {
    pub facts: Vec<Fact>,
    pub detail: J,
}

#[allow(clippy::too_many_arguments)]
fn fact(
    id: &str,
    label: &str,
    value: f64,
    unit: &str,
    step: &str,
    formula: &str,
    rows: usize,
    scope: &str,
) -> Fact {
    Fact {
        id: id.to_string(),
        label: label.to_string(),
        value,
        unit: unit.to_string(),
        provenance: Provenance {
            step: step.to_string(),
            formula: formula.to_string(),
            source_rows: rows,
            scope: scope.to_string(),
        },
    }
}

/// Descriptive headline KPIs + dead-stock detection.
pub fn kpis(t: &Table) -> Analysis {
    let n = t.nrows();
    let mut open_value = 0.0;
    let mut close_value = 0.0;
    let mut cogs = 0.0;
    let mut issued = 0.0;
    let mut opening = 0.0;
    let mut closing = 0.0;
    let mut skus: BTreeSet<String> = BTreeSet::new();
    let mut periods: BTreeSet<String> = BTreeSet::new();
    let mut issued_by_sku: BTreeMap<String, f64> = BTreeMap::new();

    for row in &t.rows {
        let e = row_econ(t, row);
        open_value += e.open_value;
        close_value += e.close_value;
        cogs += e.cogs;
        issued += e.issued_qty;
        opening += e.opening_qty;
        closing += e.closing_qty;
        skus.insert(t.text(row, canon::SKU));
        periods.insert(t.text(row, canon::PERIOD));
        *issued_by_sku.entry(t.text(row, canon::SKU)).or_insert(0.0) += e.issued_qty;
    }
    let avg_inv_value = (open_value + close_value) / 2.0;
    let turnover = if avg_inv_value > 0.0 {
        cogs / avg_inv_value
    } else {
        0.0
    };
    let avg_qty = (opening + closing) / 2.0;
    let dos = if issued > 0.0 {
        30.0 * avg_qty / issued
    } else {
        0.0
    };
    let dead: Vec<String> = issued_by_sku
        .iter()
        .filter(|(_, v)| **v == 0.0)
        .map(|(k, _)| k.clone())
        .collect();

    let facts = vec![
        fact(
            "kpi.total_inventory_value",
            "Total inventory value (closing)",
            round2(close_value),
            "currency",
            "kpis",
            "sum(closing_qty * unit_cost)",
            n,
            "all",
        ),
        fact(
            "kpi.total_issued_qty",
            "Total issued quantity",
            round6(issued),
            "pcs",
            "kpis",
            "sum(issued_qty)",
            n,
            "all",
        ),
        fact(
            "kpi.total_cogs",
            "Total COGS",
            round2(cogs),
            "currency",
            "kpis",
            "sum(issued_qty * unit_cost)",
            n,
            "all",
        ),
        fact(
            "kpi.overall_turnover",
            "Overall inventory turnover",
            round6(turnover),
            "ratio",
            "kpis",
            "COGS / avg_inventory_value",
            n,
            "all",
        ),
        fact(
            "kpi.overall_days_of_supply",
            "Overall days of supply",
            round6(dos),
            "days",
            "kpis",
            "30 * avg_qty / issued_qty",
            n,
            "all",
        ),
        fact(
            "kpi.sku_count",
            "Distinct SKUs",
            skus.len() as f64,
            "count",
            "kpis",
            "distinct(sku)",
            n,
            "all",
        ),
        fact(
            "kpi.period_count",
            "Distinct periods",
            periods.len() as f64,
            "count",
            "kpis",
            "distinct(period)",
            n,
            "all",
        ),
        fact(
            "kpi.dead_stock_sku_count",
            "Dead-stock SKUs (zero issues)",
            dead.len() as f64,
            "count",
            "kpis",
            "count(sku where sum(issued_qty)=0)",
            n,
            "all",
        ),
    ];
    Analysis {
        facts,
        detail: json!({
            "dead_stock_skus": dead,
            "periods": periods.iter().collect::<Vec<_>>(),
        }),
    }
}

/// Exact multiplicative decomposition of inventory value, analogous to
/// Revenue = customers x frequency x AOV.
pub fn decompose(t: &Table) -> Analysis {
    let n = t.nrows();
    let mut total_value = 0.0;
    let mut total_qty = 0.0;
    let mut skus: BTreeSet<String> = BTreeSet::new();
    let mut by_cat: BTreeMap<String, f64> = BTreeMap::new();
    let mut by_sku: BTreeMap<String, f64> = BTreeMap::new();

    for row in &t.rows {
        let e = row_econ(t, row);
        total_value += e.close_value;
        total_qty += e.closing_qty;
        skus.insert(t.text(row, canon::SKU));
        *by_cat.entry(t.text(row, canon::CATEGORY)).or_insert(0.0) += e.close_value;
        *by_sku.entry(t.text(row, canon::SKU)).or_insert(0.0) += e.close_value;
    }
    let n_sku = skus.len() as f64;
    let avg_qty_per_sku = if n_sku > 0.0 { total_qty / n_sku } else { 0.0 };
    let avg_value_per_unit = if total_qty > 0.0 {
        total_value / total_qty
    } else {
        0.0
    };
    // Identity: n_sku * avg_qty_per_sku * avg_value_per_unit == total_value (exact).

    let cat_detail: Vec<J> = by_cat
        .iter()
        .map(|(k, v)| {
            json!({
                "category": k,
                "inventory_value": round2(*v),
                "share_pct": if total_value > 0.0 { round6(v * 100.0 / total_value) } else { 0.0 },
            })
        })
        .collect();

    let facts = vec![
        fact(
            "decomp.total_inventory_value",
            "Total inventory value",
            round2(total_value),
            "currency",
            "decompose",
            "n_sku * avg_qty_per_sku * avg_value_per_unit",
            n,
            "all",
        ),
        fact(
            "decomp.n_sku",
            "Number of SKUs",
            round6(n_sku),
            "count",
            "decompose",
            "distinct(sku)",
            n,
            "all",
        ),
        fact(
            "decomp.avg_qty_per_sku",
            "Avg closing qty per SKU",
            round6(avg_qty_per_sku),
            "pcs",
            "decompose",
            "total_closing_qty / n_sku",
            n,
            "all",
        ),
        fact(
            "decomp.avg_value_per_unit",
            "Avg value per unit (weighted cost)",
            round6(avg_value_per_unit),
            "currency",
            "decompose",
            "total_value / total_qty",
            n,
            "all",
        ),
    ];
    Analysis {
        facts,
        detail: json!({
            "identity": "total_inventory_value = n_sku x avg_qty_per_sku x avg_value_per_unit",
            "by_category": cat_detail,
            "by_sku": by_sku.iter().map(|(k,v)| json!({"sku":k,"inventory_value":round2(*v)})).collect::<Vec<_>>(),
        }),
    }
}

/// Pareto (80/20) ranking by a measure over a dimension.
pub fn pareto(t: &Table, dim: &str, measure: &str) -> Result<Analysis> {
    t.require(dim)?;
    let n = t.nrows();
    let mut totals: BTreeMap<String, f64> = BTreeMap::new();
    for row in &t.rows {
        let e = row_econ(t, row);
        let m = match measure {
            "inventory_value" => e.close_value,
            "cogs" => e.cogs,
            _ => e.issued_qty, // default
        };
        *totals.entry(t.text(row, dim)).or_insert(0.0) += m;
    }
    let grand: f64 = totals.values().sum();
    // Sort by measure desc, then key asc for determinism.
    let mut ranked: Vec<(String, f64)> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then_with(|| a.0.cmp(&b.0)));

    let mut cum = 0.0;
    let mut vital_few = 0usize;
    let mut crossed = false;
    let mut rows_out: Vec<J> = Vec::new();
    let mut top1_share = 0.0;
    for (i, (key, val)) in ranked.iter().enumerate() {
        cum += *val;
        let cum_pct = if grand > 0.0 {
            cum * 100.0 / grand
        } else {
            0.0
        };
        let share = if grand > 0.0 {
            val * 100.0 / grand
        } else {
            0.0
        };
        if i == 0 {
            top1_share = share;
        }
        // vital few = everything up to and including the item crossing 80%.
        let is_vital = if !crossed {
            vital_few += 1;
            if cum_pct >= 80.0 {
                crossed = true;
            }
            true
        } else {
            false
        };
        rows_out.push(json!({
            "rank": i + 1,
            dim: key,
            "measure": round6(*val),
            "share_pct": round6(share),
            "cumulative_pct": round6(cum_pct),
            "vital_few": is_vital,
        }));
    }
    let vital_share = if grand > 0.0 {
        ranked.iter().take(vital_few).map(|(_, v)| v).sum::<f64>() * 100.0 / grand
    } else {
        0.0
    };

    let facts = vec![
        fact(
            "pareto.vital_few_count",
            &format!("Vital-few {} count (>=80% of {})", dim, measure),
            vital_few as f64,
            "count",
            "pareto",
            "items until cumulative share >= 80%",
            n,
            measure,
        ),
        fact(
            "pareto.vital_few_share_pct",
            "Vital-few share of total",
            round6(vital_share),
            "pct",
            "pareto",
            "sum(vital few) / grand total",
            n,
            measure,
        ),
        fact(
            "pareto.top1_share_pct",
            "Top item share",
            round6(top1_share),
            "pct",
            "pareto",
            "top item / grand total",
            n,
            measure,
        ),
        fact(
            "pareto.total_items",
            "Total items ranked",
            ranked.len() as f64,
            "count",
            "pareto",
            "distinct(dim)",
            n,
            dim,
        ),
    ];
    Ok(Analysis {
        facts,
        detail: json!({ "dimension": dim, "measure": measure, "ranking": rows_out }),
    })
}

/// Variance of an actual measure against a plan, by period x category.
pub fn variance(t: &Table, plan: &Table, metric: &str) -> Result<Analysis> {
    let n = t.nrows();
    // actual[(period,category)] = measure
    let mut actual: BTreeMap<(String, String), f64> = BTreeMap::new();
    for row in &t.rows {
        let e = row_econ(t, row);
        let m = match metric {
            "closing_qty" => e.closing_qty,
            "inventory_value" => e.close_value,
            _ => e.issued_qty,
        };
        let key = (t.text(row, canon::PERIOD), t.text(row, canon::CATEGORY));
        *actual.entry(key).or_insert(0.0) += m;
    }
    // plan rows: period, category, metric, plan_value
    let mut plan_map: BTreeMap<(String, String), f64> = BTreeMap::new();
    for row in &plan.rows {
        let pm = plan.text(row, "metric");
        if !pm.is_empty() && pm != metric {
            continue;
        }
        let key = (plan.text(row, "period"), plan.text(row, "category"));
        let v = plan.num(row, "plan_value");
        *plan_map.entry(key).or_insert(0.0) += v;
    }

    let mut keys: BTreeSet<(String, String)> = BTreeSet::new();
    keys.extend(actual.keys().cloned());
    keys.extend(plan_map.keys().cloned());

    let mut rows_out = Vec::new();
    let mut tot_actual = 0.0;
    let mut tot_plan = 0.0;
    for (period, category) in &keys {
        let a = *actual
            .get(&(period.clone(), category.clone()))
            .unwrap_or(&0.0);
        let p = *plan_map
            .get(&(period.clone(), category.clone()))
            .unwrap_or(&0.0);
        tot_actual += a;
        tot_plan += p;
        let delta = a - p;
        let pct = if p != 0.0 { delta * 100.0 / p } else { 0.0 };
        rows_out.push(json!({
            "period": period,
            "category": category,
            "actual": round6(a),
            "plan": round6(p),
            "delta": round6(delta),
            "delta_pct": round6(pct),
        }));
    }
    let tot_delta = tot_actual - tot_plan;
    let tot_pct = if tot_plan != 0.0 {
        tot_delta * 100.0 / tot_plan
    } else {
        0.0
    };

    let facts = vec![
        fact(
            "variance.metric",
            &format!("Variance metric: {}", metric),
            0.0,
            metric,
            "variance",
            "actual vs plan",
            n,
            metric,
        ),
        fact(
            "variance.total_actual",
            "Total actual",
            round6(tot_actual),
            metric,
            "variance",
            "sum(actual)",
            n,
            metric,
        ),
        fact(
            "variance.total_plan",
            "Total plan",
            round6(tot_plan),
            metric,
            "variance",
            "sum(plan)",
            n,
            metric,
        ),
        fact(
            "variance.total_delta",
            "Total delta (actual - plan)",
            round6(tot_delta),
            metric,
            "variance",
            "actual - plan",
            n,
            metric,
        ),
        fact(
            "variance.total_delta_pct",
            "Total delta %",
            round6(tot_pct),
            "pct",
            "variance",
            "delta / plan * 100",
            n,
            metric,
        ),
    ];
    Ok(Analysis {
        facts,
        detail: json!({ "metric": metric, "rows": rows_out }),
    })
}

pub struct ForecastOpts {
    pub measure: String,
    pub method: String, // naive | ma | holt
    pub horizon: usize,
    pub growth_pct: f64,     // what-if demand adjustment
    pub lead_time_days: f64, // reorder calc
    pub safety_stock: f64,
    pub days_in_period: f64,
}

impl Default for ForecastOpts {
    fn default() -> Self {
        ForecastOpts {
            measure: "issued_qty".to_string(),
            method: "holt".to_string(),
            horizon: 1,
            growth_pct: 0.0,
            lead_time_days: 7.0,
            safety_stock: 0.0,
            days_in_period: 30.0,
        }
    }
}

/// Forecast per SKU + reorder / stockout assessment (what-if via growth_pct).
pub fn forecast(t: &Table, opts: &ForecastOpts) -> Analysis {
    let n = t.nrows();
    // series[sku][period] = measure ; also track last closing per sku (latest period)
    let mut series: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut last_closing: BTreeMap<String, (String, f64)> = BTreeMap::new();
    for row in &t.rows {
        let e = row_econ(t, row);
        let m = match opts.measure.as_str() {
            "received_qty" => e.received_qty,
            "closing_qty" => e.closing_qty,
            _ => e.issued_qty,
        };
        let sku = t.text(row, canon::SKU);
        let period = t.text(row, canon::PERIOD);
        *series
            .entry(sku.clone())
            .or_default()
            .entry(period.clone())
            .or_insert(0.0) += m;
        let entry = last_closing.entry(sku).or_insert((String::new(), 0.0));
        if period >= entry.0 {
            *entry = (period, e.closing_qty);
        }
    }

    let mut rows_out = Vec::new();
    let mut total_next = 0.0;
    let mut stockout_risk = 0usize;
    for (sku, by_period) in &series {
        let hist: Vec<f64> = by_period.values().cloned().collect(); // period keys sorted => chronological
        let base = forecast_series(&hist, &opts.method, opts.horizon);
        let adj = base * (1.0 + opts.growth_pct / 100.0);
        let fc = adj.max(0.0);
        total_next += fc;
        let last_close = last_closing.get(sku).map(|(_, c)| *c).unwrap_or(0.0);
        let avg_daily = fc / opts.days_in_period.max(1.0);
        let reorder_point = avg_daily * opts.lead_time_days + opts.safety_stock;
        let projected_closing = last_close - fc; // consumption next period, no inflow
        let risk = projected_closing < opts.safety_stock;
        if risk {
            stockout_risk += 1;
        }
        rows_out.push(json!({
            "sku": sku,
            "history": hist.iter().map(|x| round6(*x)).collect::<Vec<_>>(),
            "forecast_next": round6(fc),
            "method": opts.method,
            "last_closing": round6(last_close),
            "projected_closing": round6(projected_closing),
            "reorder_point": round6(reorder_point),
            "stockout_risk": risk,
        }));
    }

    let facts = vec![
        fact(
            "forecast.total_next_issued",
            &format!("Total next-period {}", opts.measure),
            round6(total_next),
            "pcs",
            "forecast",
            &format!(
                "sum({} forecast, method={}, growth={}%)",
                opts.measure, opts.method, opts.growth_pct
            ),
            n,
            "next period",
        ),
        fact(
            "forecast.stockout_risk_sku_count",
            "SKUs at stockout risk",
            stockout_risk as f64,
            "count",
            "forecast",
            "projected_closing < safety_stock",
            n,
            "next period",
        ),
        fact(
            "forecast.horizon",
            "Forecast horizon (periods)",
            opts.horizon as f64,
            "count",
            "forecast",
            "parameter",
            n,
            "",
        ),
    ];
    Analysis {
        facts,
        detail: json!({
            "method": opts.method,
            "growth_pct": opts.growth_pct,
            "lead_time_days": opts.lead_time_days,
            "safety_stock": opts.safety_stock,
            "skus": rows_out,
        }),
    }
}

/// Core forecasting math: naive / moving-average / Holt (level+trend).
fn forecast_series(y: &[f64], method: &str, horizon: usize) -> f64 {
    if y.is_empty() {
        return 0.0;
    }
    let h = horizon.max(1) as f64;
    match method {
        "naive" => *y.last().unwrap(),
        "ma" => {
            let k = y.len().min(3);
            let s: f64 = y[y.len() - k..].iter().sum();
            s / k as f64
        }
        _ => {
            // Holt's linear (additive trend), alpha=0.5, beta=0.3.
            if y.len() == 1 {
                return y[0];
            }
            let alpha = 0.5;
            let beta = 0.3;
            let mut level = y[0];
            let mut trend = y[1] - y[0];
            for &obs in &y[1..] {
                let prev_level = level;
                level = alpha * obs + (1.0 - alpha) * (level + trend);
                trend = beta * (level - prev_level) + (1.0 - beta) * trend;
            }
            level + h * trend
        }
    }
}

#[cfg(test)]
mod tests {
    use super::forecast_series;

    #[test]
    fn naive_returns_last() {
        assert_eq!(forecast_series(&[5.0, 9.0, 7.0], "naive", 1), 7.0);
    }

    #[test]
    fn ma_averages_last_three() {
        let f = forecast_series(&[10.0, 20.0, 30.0], "ma", 1);
        assert!((f - 20.0).abs() < 1e-9);
    }

    #[test]
    fn holt_projects_trend_upward() {
        // Perfect linear series 10,20,30 -> next should be ~40.
        let f = forecast_series(&[10.0, 20.0, 30.0], "holt", 1);
        assert!(f > 30.0, "expected growth beyond last point, got {f}");
    }

    #[test]
    fn single_point_is_flat() {
        assert_eq!(forecast_series(&[42.0], "holt", 1), 42.0);
    }
}
