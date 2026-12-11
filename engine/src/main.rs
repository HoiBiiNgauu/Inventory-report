//! invrep — the deterministic inventory reporting engine.
//!
//! One subcommand per pipeline step. Every command reads files / JSON and writes
//! JSON (or rendered text) to stdout, so Claude Code can chain them and never has
//! to do arithmetic itself. The numbers live here; the LLM only narrates them.

mod analytics;
mod core;
mod facts;
mod ingest;
mod qc;
mod serve;
mod transform;

use analytics::ForecastOpts;
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "invrep", version, about = "Inventory data->report engine")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Load a source file and report its structure (columns, inferred types, sample).
    Ingest { path: PathBuf },
    /// Data-quality profile: nulls, mixed types, duplicates, outliers.
    Profile { path: PathBuf },
    /// Map a raw source onto the canonical schema (prints canonical records JSON).
    Normalize {
        path: PathBuf,
        /// JSON mapping file (see data/mappings/*.json).
        #[arg(long)]
        map: PathBuf,
    },
    /// Merge canonical record files into one canonical table.
    Merge {
        /// One or more canonical records JSON files.
        inputs: Vec<PathBuf>,
        /// Drop exact duplicate rows.
        #[arg(long)]
        dedup: bool,
    },
    /// Aggregate canonical records by dimensions (comma-separated).
    Aggregate {
        input: PathBuf,
        #[arg(long, default_value = "category,period")]
        by: String,
    },
    /// Exact inventory-value decomposition (n_sku x avg_qty x avg_value_per_unit).
    Decompose { input: PathBuf },
    /// Pareto (80/20) ranking.
    Pareto {
        input: PathBuf,
        #[arg(long, default_value = "sku")]
        by: String,
        #[arg(long, default_value = "issued_qty")]
        measure: String,
    },
    /// Variance of actual vs plan, by period x category.
    Variance {
        input: PathBuf,
        #[arg(long)]
        plan: PathBuf,
        #[arg(long, default_value = "issued_qty")]
        metric: String,
    },
    /// Forecast next period per SKU + reorder/stockout assessment (what-if).
    Forecast {
        input: PathBuf,
        #[arg(long, default_value = "issued_qty")]
        measure: String,
        #[arg(long, default_value = "holt")]
        method: String,
        #[arg(long, default_value_t = 1)]
        horizon: usize,
        /// What-if demand adjustment, percent (e.g. 10 = +10%).
        #[arg(long, default_value_t = 0.0)]
        growth_pct: f64,
        #[arg(long, default_value_t = 7.0)]
        lead_time_days: f64,
        #[arg(long, default_value_t = 0.0)]
        safety_stock: f64,
        #[arg(long, default_value_t = 30.0)]
        days_in_period: f64,
    },
    /// Build the consolidated facts manifest (single source of truth for reports).
    Facts {
        input: PathBuf,
        #[arg(long)]
        plan: Option<PathBuf>,
        #[arg(long, default_value = "issued_qty")]
        variance_metric: String,
        #[arg(long, default_value = "holt")]
        method: String,
        #[arg(long, default_value_t = 0.0)]
        growth_pct: f64,
        #[arg(long, default_value_t = 7.0)]
        lead_time_days: f64,
        #[arg(long, default_value_t = 0.0)]
        safety_stock: f64,
    },
    /// Anti-hallucination gate: check every {{fact.id}} in a report exists.
    /// Exit code 2 if any cited id is not in the manifest.
    Verify {
        #[arg(long)]
        facts: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Substitute {{fact.id}} tokens in a report with their values.
    Render {
        #[arg(long)]
        facts: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Local web GUI for data engineers, on http://127.0.0.1 only.
    Serve {
        /// Project root (the folder holding data/ and reports/).
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Pipeline config, relative to the root.
        #[arg(long, default_value = "data/config/pipeline.json")]
        config: PathBuf,
        /// 0 picks a free port.
        #[arg(long, default_value_t = 8770)]
        port: u16,
        /// Serve the GUI files from this folder instead of the built-in copy.
        #[arg(long)]
        gui: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {:#}", e);
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Ingest { path } => {
            let table = ingest::load(&path)?;
            print_json(&ingest::structure_report(&path, &table))?;
        }
        Cmd::Profile { path } => {
            let table = ingest::load(&path)?;
            print_json(&qc::profile(&table))?;
        }
        Cmd::Normalize { path, map } => {
            let src = ingest::load(&path)?;
            let m = transform::load_map(&map)?;
            let out = transform::normalize(&src, &m)?;
            print_json(&out.to_records())?;
        }
        Cmd::Merge { inputs, dedup } => {
            let mut tables = Vec::new();
            for p in &inputs {
                tables.push(transform::read_canonical(p)?);
            }
            let merged = transform::merge(&tables, dedup);
            print_json(&merged.to_records())?;
        }
        Cmd::Aggregate { input, by } => {
            let t = transform::read_canonical(&input)?;
            let dims: Vec<String> = split_csv(&by);
            print_json(&transform::aggregate_report(&t, &dims)?)?;
        }
        Cmd::Decompose { input } => {
            let t = transform::read_canonical(&input)?;
            let a = analytics::decompose(&t);
            print_analysis(a)?;
        }
        Cmd::Pareto { input, by, measure } => {
            let t = transform::read_canonical(&input)?;
            let a = analytics::pareto(&t, &by, &measure)?;
            print_analysis(a)?;
        }
        Cmd::Variance {
            input,
            plan,
            metric,
        } => {
            let t = transform::read_canonical(&input)?;
            let p = ingest::load(&plan)?;
            let a = analytics::variance(&t, &p, &metric)?;
            print_analysis(a)?;
        }
        Cmd::Forecast {
            input,
            measure,
            method,
            horizon,
            growth_pct,
            lead_time_days,
            safety_stock,
            days_in_period,
        } => {
            let t = transform::read_canonical(&input)?;
            let opts = ForecastOpts {
                measure,
                method,
                horizon,
                growth_pct,
                lead_time_days,
                safety_stock,
                days_in_period,
            };
            let a = analytics::forecast(&t, &opts);
            print_analysis(a)?;
        }
        Cmd::Facts {
            input,
            plan,
            variance_metric,
            method,
            growth_pct,
            lead_time_days,
            safety_stock,
        } => {
            let t = transform::read_canonical(&input)?;
            let plan_table = match &plan {
                Some(p) => Some(ingest::load(p)?),
                None => None,
            };
            let opts = ForecastOpts {
                method,
                growth_pct,
                lead_time_days,
                safety_stock,
                ..ForecastOpts::default()
            };
            let manifest = facts::build_manifest(&t, plan_table.as_ref(), &variance_metric, &opts)?;
            print_json(&manifest.to_json())?;
        }
        Cmd::Verify { facts, report } => {
            let values = facts::load_values(&facts)?;
            let text = core::read_text(&report)?;
            let (rep, pass) = facts::verify(&values, &text);
            print_json(&rep)?;
            if !pass {
                return Ok(ExitCode::from(2));
            }
        }
        Cmd::Render { facts, report } => {
            let values = facts::load_values(&facts)?;
            let text = core::read_text(&report)?;
            let (rendered, warnings) = facts::render(&values, &text);
            if !warnings.is_empty() {
                eprintln!("warning: unresolved citations: {}", warnings.join(", "));
            }
            print!("{}", rendered);
        }
        Cmd::Serve {
            root,
            config,
            port,
            gui,
        } => serve::run(serve::Options {
            root,
            config,
            port,
            gui,
        })?,
    }
    Ok(ExitCode::SUCCESS)
}

fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn print_json(v: &serde_json::Value) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).context("serializing")?
    );
    Ok(())
}

fn print_analysis(a: analytics::Analysis) -> Result<()> {
    let facts_json: Vec<serde_json::Value> = a.facts.iter().map(|f| f.to_json()).collect();
    print_json(&serde_json::json!({ "facts": facts_json, "detail": a.detail }))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn data(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(rel)
    }

    /// Build the canonical table from the sample sources the same way the CLI does.
    fn canonical() -> core::Table {
        let hn = ingest::load(&data("data/samples/source_hn.csv")).unwrap();
        let hmap = transform::load_map(&data("data/mappings/map_hn.json")).unwrap();
        let hn = transform::normalize(&hn, &hmap).unwrap();
        let sg = ingest::load(&data("data/samples/source_sg.json")).unwrap();
        let smap = transform::load_map(&data("data/mappings/map_sg.json")).unwrap();
        let sg = transform::normalize(&sg, &smap).unwrap();
        transform::merge(&[hn, sg], true)
    }

    /// Golden values: if the engine's arithmetic drifts, this fails.
    #[test]
    fn golden_facts_on_samples() {
        let t = canonical();
        assert_eq!(t.nrows(), 27, "dedup should leave 27 rows");

        let plan = ingest::load(&data("data/config/plan.csv")).unwrap();
        let opts = analytics::ForecastOpts::default();
        let m = facts::build_manifest(&t, Some(&plan), "issued_qty", &opts).unwrap();
        let v = m.values();

        assert_eq!(v["kpi.total_issued_qty"], 4072.0);
        assert_eq!(v["kpi.total_inventory_value"], 10098.0);
        assert_eq!(v["kpi.total_cogs"], 20998.0);
        assert_eq!(v["kpi.sku_count"], 6.0);
        assert_eq!(v["kpi.period_count"], 3.0);
        assert_eq!(v["kpi.dead_stock_sku_count"], 1.0);
        assert_eq!(v["variance.total_plan"], 3950.0);
        assert_eq!(v["variance.total_delta"], 122.0);
        assert_eq!(v["pareto.vital_few_count"], 3.0);

        // Decomposition identity: n_sku * avg_qty * avg_value == total value (within rounding).
        let id = v["decomp.n_sku"] * v["decomp.avg_qty_per_sku"] * v["decomp.avg_value_per_unit"];
        assert!(
            (id - v["decomp.total_inventory_value"]).abs() < 1.0,
            "decomposition identity broken: {id} vs {}",
            v["decomp.total_inventory_value"]
        );
    }

    /// The build must be deterministic: identical bytes on repeated runs.
    #[test]
    fn manifest_is_reproducible() {
        let t = canonical();
        let opts = analytics::ForecastOpts::default();
        let a = facts::build_manifest(&t, None, "issued_qty", &opts).unwrap();
        let b = facts::build_manifest(&t, None, "issued_qty", &opts).unwrap();
        let sa = serde_json::to_string(&a.to_json()).unwrap();
        let sb = serde_json::to_string(&b.to_json()).unwrap();
        assert_eq!(sa, sb);
    }

    /// The anti-hallucination gate: real ids pass, invented ids fail.
    #[test]
    fn verify_and_render_gate() {
        let t = canonical();
        let opts = analytics::ForecastOpts::default();
        let vals = facts::build_manifest(&t, None, "issued_qty", &opts)
            .unwrap()
            .values();

        let (_r, pass) = facts::verify(&vals, "SKUs: {{kpi.sku_count}}");
        assert!(pass);

        let (_r2, fail) = facts::verify(&vals, "fake {{kpi.not_a_real_fact}}");
        assert!(!fail);

        let (rendered, warnings) = facts::render(&vals, "n={{kpi.sku_count}}");
        assert_eq!(rendered, "n=6");
        assert!(warnings.is_empty());
    }
}
