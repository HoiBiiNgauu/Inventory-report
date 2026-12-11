//! `invrep serve`: the local web GUI for data engineers.
//!
//! Serves the files in `gui/` (embedded at build time) and a small JSON API that
//! runs the same engine functions the CLI runs, in-process. It listens on
//! 127.0.0.1 only, and reads only the files `data/config/pipeline.json` names,
//! inside the folders governance.yaml allows, so cost data never leaves the machine.

use crate::analytics::ForecastOpts;
use crate::core::{round6, Table, Value};
use crate::{facts, ingest, qc, transform};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value as J};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What `invrep serve` was asked to do.
pub struct Options {
    pub root: PathBuf,
    pub config: PathBuf,
    pub port: u16,
    pub gui: Option<PathBuf>,
}

/// Start the server and block until the process is stopped.
pub fn run(opts: Options) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", opts.port))
        .with_context(|| format!("binding 127.0.0.1:{}", opts.port))?;
    let port = listener.local_addr()?.port();
    let app = Arc::new(App::new(&opts.root, &opts.config, opts.gui, port)?);
    app.load_config()?; // fail fast on a broken config

    println!("listening on http://127.0.0.1:{port}");
    println!("press Ctrl+C to stop");
    std::io::stdout().flush().ok();

    for stream in listener.incoming().flatten() {
        let app = Arc::clone(&app);
        std::thread::spawn(move || app.serve_connection(stream));
    }
    Ok(())
}

// ------------------------------------------------------------------ app state

struct App {
    root: PathBuf,
    config: PathBuf,
    reports: PathBuf,
    gui: Option<PathBuf>,
    port: u16,
    allowed: Vec<PathBuf>,
    last: Mutex<Option<Arc<RunState>>>,
}

/// The last pipeline run, kept so the quality and drill-down views need no rerun.
struct RunState {
    tables: Vec<TableRun>,
    manifest: J,
}

/// One table the GUI can inspect: a raw source, or the merged canonical table.
struct TableRun {
    key: String,
    name: String,
    csv: bool,
    table: Table,
    quality: J,
    sensitive: Vec<String>,
}

impl RunState {
    fn table(&self, key: &str) -> Result<&TableRun> {
        self.tables
            .iter()
            .find(|t| t.key == key)
            .ok_or_else(|| anyhow!("table `{key}` is not in the last run"))
    }

    fn canonical(&self) -> &TableRun {
        self.tables
            .last()
            .expect("a run always ends with the canonical table")
    }
}

#[derive(Deserialize)]
struct ConfigFile {
    sources: Vec<SourceEntry>,
    #[serde(default)]
    plan: Option<String>,
    #[serde(default = "yes")]
    dedup: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct SourceEntry {
    name: String,
    path: String,
    map: String,
}

struct Config {
    sources: Vec<Source>,
    plan: Option<Resolved>,
    dedup: bool,
}

struct Source {
    name: String,
    file: Resolved,
    map: Resolved,
}

/// A project file: as written in the config, and as checked on disk.
struct Resolved {
    rel: String,
    abs: PathBuf,
}

#[derive(Deserialize, Default)]
struct RunRequest {
    sources: Option<Vec<usize>>,
    dedup: Option<bool>,
}

impl App {
    fn new(root: &Path, config: &Path, gui: Option<PathBuf>, port: u16) -> Result<App> {
        let root = root
            .canonicalize()
            .with_context(|| format!("project root {}", root.display()))?;
        let allowed = allowed_read_paths(&root);
        if allowed.is_empty() {
            bail!(
                "none of governance.yaml's allowed_read_paths exist under {}",
                root.display()
            );
        }
        Ok(App {
            config: root.join(config),
            reports: root.join("reports"),
            root,
            gui,
            port,
            allowed,
            last: Mutex::new(None),
        })
    }

    /// Re-read on every request, so an edited config applies on the next run.
    fn load_config(&self) -> Result<Config> {
        let text = std::fs::read_to_string(&self.config)
            .with_context(|| format!("reading {}", self.config.display()))?;
        let file: ConfigFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .with_context(|| format!("parsing {}", self.config.display()))?;
        if file.sources.is_empty() {
            bail!("{} lists no sources", self.config.display());
        }
        let mut sources = Vec::new();
        for s in file.sources {
            sources.push(Source {
                file: self.resolve(&s.path)?,
                map: self.resolve(&s.map)?,
                name: s.name,
            });
        }
        let plan = match file.plan {
            Some(p) => Some(self.resolve(&p)?),
            None => None,
        };
        Ok(Config {
            sources,
            plan,
            dedup: file.dedup,
        })
    }

    /// The path guard: a configured file must exist inside an allowed folder.
    fn resolve(&self, rel: &str) -> Result<Resolved> {
        let abs = self
            .root
            .join(rel)
            .canonicalize()
            .with_context(|| format!("reading {rel}"))?;
        if !self.allowed.iter().any(|dir| abs.starts_with(dir)) {
            bail!("{rel} is outside the folders governance.yaml allows (allowed_read_paths)");
        }
        Ok(Resolved {
            rel: rel.replace('\\', "/"),
            abs,
        })
    }

    fn last_run(&self) -> Result<Arc<RunState>> {
        self.last
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("run the pipeline first"))
    }

    // ------------------------------------------------------------- connection

    fn serve_connection(&self, stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let response = match read_request(&stream) {
            Ok(req) => catch_unwind(AssertUnwindSafe(|| self.handle(&req)))
                .unwrap_or_else(|_| Response::error(500, "internal error: the request crashed")),
            Err(e) => Response::error(e.status, &e.message),
        };
        let _ = write_response(&stream, &response);
        let _ = stream.shutdown(Shutdown::Both);
    }

    fn handle(&self, req: &Request) -> Response {
        if !self.host_ok(req) {
            return Response::error(403, "forbidden: open the GUI at http://127.0.0.1");
        }
        if req.method == "POST" && !self.origin_ok(req) {
            return Response::error(403, "forbidden: cross-site request");
        }
        let api = |result: Result<J>| match result {
            Ok(body) => Response::json(200, &body),
            Err(e) => Response::error(400, &format!("{e:#}")),
        };
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/") => self.asset("index.html"),
            ("GET", "/api/config") => api(self.api_config()),
            ("POST", "/api/run") => api(self.api_run(&req.body)),
            ("GET", "/api/quality") => api(self.api_quality(&req.query)),
            ("GET", "/api/rows") => api(self.api_rows(&req.query)),
            ("GET", "/api/facts") => api(self.last_run().map(|s| s.manifest.clone())),
            ("POST", "/api/save") => api(self.api_save()),
            ("GET", path) if ASSETS.iter().any(|a| path == format!("/{}", a.0)) => {
                self.asset(&path[1..])
            }
            (_, path) if path.starts_with("/api/") => Response::error(405, "method not allowed"),
            _ => Response::error(404, "not found"),
        }
    }

    /// Only our own address: blocks DNS-rebinding pages from reaching the API.
    fn host_ok(&self, req: &Request) -> bool {
        req.headers
            .get("host")
            .map(|h| self.is_own(&format!("http://{}", h.to_ascii_lowercase())))
            .unwrap_or(false)
    }

    /// Browsers send Origin on every cross-site POST; tools such as curl send none.
    fn origin_ok(&self, req: &Request) -> bool {
        req.headers
            .get("origin")
            .map(|o| self.is_own(&o.to_ascii_lowercase()))
            .unwrap_or(true)
    }

    fn is_own(&self, origin: &str) -> bool {
        origin == format!("http://127.0.0.1:{}", self.port)
            || origin == format!("http://localhost:{}", self.port)
    }

    fn asset(&self, name: &str) -> Response {
        let Some((_, content_type, embedded)) = ASSETS.iter().find(|a| a.0 == name) else {
            return Response::error(404, "not found");
        };
        let body = match &self.gui {
            Some(dir) => match std::fs::read(dir.join(name)) {
                Ok(bytes) => bytes,
                Err(e) => return Response::error(500, &format!("reading gui/{name}: {e}")),
            },
            None => embedded.as_bytes().to_vec(),
        };
        Response {
            status: 200,
            content_type,
            cache: "no-cache",
            body,
        }
    }

    // -------------------------------------------------------------------- api

    fn api_config(&self) -> Result<J> {
        let cfg = self.load_config()?;
        let sources: Vec<J> = cfg
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| {
                json!({
                    "index": i,
                    "name": s.name,
                    "file": s.file.rel,
                    "format": extension(&s.file.rel),
                    "map": s.map.rel,
                })
            })
            .collect();
        Ok(json!({
            "sources": sources,
            "plan": cfg.plan.map(|p| p.rel),
            "dedup": cfg.dedup,
            "config": rel_to(&self.root, &self.config),
        }))
    }

    fn api_run(&self, body: &[u8]) -> Result<J> {
        let request: RunRequest = if body.iter().all(u8::is_ascii_whitespace) {
            RunRequest::default()
        } else {
            serde_json::from_slice(body).context("reading the run request")?
        };
        let (state, summary) = self.run_pipeline(request)?;
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(state));
        // A log line for the terminal; a closed stdout must not fail the request.
        let _ = writeln!(
            std::io::stdout(),
            "run: {} source(s), {} rows, {} facts in {} ms",
            summary["sources"].as_array().map_or(0, Vec::len),
            summary["merge"]["rows_out"],
            summary["facts"]["count"],
            summary["elapsed_ms"]
        );
        Ok(summary)
    }

    fn run_pipeline(&self, request: RunRequest) -> Result<(RunState, J)> {
        let started = Instant::now();
        let cfg = self.load_config()?;
        let picked = request
            .sources
            .unwrap_or_else(|| (0..cfg.sources.len()).collect());
        if picked.is_empty() {
            bail!("choose at least one source");
        }
        let dedup = request.dedup.unwrap_or(cfg.dedup);

        let mut tables = Vec::new();
        let mut cards = Vec::new();
        let mut normalized = Vec::new();
        for &index in &picked {
            let src = cfg
                .sources
                .get(index)
                .ok_or_else(|| anyhow!("source #{index} is not in the config"))?;

            let clock = Instant::now();
            let raw = ingest::load(&src.file.abs)?;
            let structure = ingest::structure_report(Path::new(&src.file.rel), &raw);
            let ingest_ms = ms(clock);

            let clock = Instant::now();
            let profile = qc::profile(&raw);
            let profile_ms = ms(clock);

            let clock = Instant::now();
            let map = transform::load_map(&src.map.abs)?;
            let canonical = cli_hop(transform::normalize(&raw, &map)?);
            let normalize_ms = ms(clock);

            let cost = map
                .cost_column
                .clone()
                .unwrap_or_else(|| "unit_cost".to_string());
            let sensitive: Vec<String> = map
                .columns
                .iter()
                .filter(|(_, canon)| **canon == cost)
                .map(|(raw_col, _)| raw_col.clone())
                .collect();
            let checks = Checks::of(&profile);
            cards.push(json!({
                "key": index.to_string(),
                "index": index,
                "name": src.name,
                "file": src.file.rel,
                "format": extension(&src.file.rel),
                "map": src.map.rel,
                "ingest": { "ms": ingest_ms, "rows": raw.nrows(), "columns": raw.columns.len() },
                "profile": {
                    "ms": profile_ms,
                    "issues": checks.issues,
                    "outliers": checks.outliers,
                    "flags": checks.flags.clone(),
                },
                "normalize": {
                    "ms": normalize_ms,
                    "rows": canonical.nrows(),
                    "mapping": {
                        "columns": map.columns,
                        "constants": map.constants,
                        "unit_column": map.unit_column,
                        "unit_map": map.unit_map,
                        "quantity_columns": map.quantity_columns,
                        "category_map": map.category_map,
                    },
                },
            }));
            tables.push(TableRun::new(
                index.to_string(),
                src.name.clone(),
                extension(&src.file.rel) == "csv",
                raw,
                &structure,
                &profile,
                checks,
                sensitive,
            ));
            normalized.push(canonical);
        }

        let clock = Instant::now();
        let rows_in: usize = normalized.iter().map(Table::nrows).sum();
        let merged = cli_hop(transform::merge(&normalized, dedup));
        let merge_ms = ms(clock);

        let clock = Instant::now();
        let plan = match &cfg.plan {
            Some(p) => Some(ingest::load(&p.abs)?),
            None => None,
        };
        let manifest = facts::build_manifest(
            &merged,
            plan.as_ref(),
            "issued_qty",
            &ForecastOpts::default(),
        )?
        .to_json();
        let facts_ms = ms(clock);

        let structure = ingest::structure_report(Path::new("canonical (merged)"), &merged);
        let profile = qc::profile(&merged);
        let checks = Checks::of(&profile);
        let canonical_summary = json!({
            "key": "canonical",
            "rows": merged.nrows(),
            "issues": checks.issues,
            "outliers": checks.outliers,
        });
        let rows_out = merged.nrows();
        tables.push(TableRun::new(
            "canonical".to_string(),
            "Canonical (merged)".to_string(),
            false,
            merged,
            &structure,
            &profile,
            checks,
            vec!["unit_cost".to_string()],
        ));

        let headline: Vec<J> = HEADLINE
            .iter()
            .filter_map(|id| manifest["facts"].get(*id).map(|f| (id, f)))
            .map(|(id, f)| {
                json!({
                    "id": id,
                    "label": f["label"],
                    "value": f["value"],
                    "unit": f["unit"],
                    "formula": f["provenance"]["formula"],
                })
            })
            .collect();
        let summary = json!({
            "elapsed_ms": ms(started),
            "sources": cards,
            "merge": {
                "ms": merge_ms,
                "rows_in": rows_in,
                "rows_out": rows_out,
                "removed": rows_in - rows_out,
                "dedup": dedup,
            },
            "canonical": canonical_summary,
            "facts": {
                "ms": facts_ms,
                "count": manifest["count"],
                "plan": cfg.plan.map(|p| p.rel),
                "headline": headline,
            },
        });
        Ok((RunState { tables, manifest }, summary))
    }

    fn api_quality(&self, query: &HashMap<String, String>) -> Result<J> {
        let state = self.last_run()?;
        let key = query.get("table").map_or("canonical", String::as_str);
        Ok(state.table(key)?.quality.clone())
    }

    fn api_rows(&self, query: &HashMap<String, String>) -> Result<J> {
        let state = self.last_run()?;
        let run = state.table(query.get("table").map_or("canonical", String::as_str))?;
        let issue = query.get("issue").map_or("all", String::as_str);
        let column = query.get("column").filter(|c| !c.is_empty());
        let offset: usize = number(query, "offset", 0)?;
        let limit: usize = number::<usize>(query, "limit", 200)?.clamp(1, 500);

        let index = match column {
            Some(name) => Some(run.table.require(name)?),
            None => None,
        };
        let matches = find_rows(&run.table, issue, index)?;
        let rows: Vec<J> = matches
            .iter()
            .skip(offset)
            .take(limit)
            .map(|m| {
                // Row 1 is the first data row; in a CSV the header is line 1.
                let line = run.csv.then_some(m.row + 2);
                json!({
                    "row": m.row + 1,
                    "line": line,
                    "same_as": m.same_as.map(|r| r + 1),
                    "values": run.table.rows[m.row].iter().map(Value::to_json).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(json!({
            "table": run.key,
            "name": run.name,
            "issue": issue,
            "column": column,
            "columns": run.table.columns,
            "sensitive": run.sensitive,
            "total": matches.len(),
            "offset": offset,
            "rows": rows,
        }))
    }

    /// The same files `run_pipeline.ps1` writes, from the last run.
    fn api_save(&self) -> Result<J> {
        let state = self.last_run()?;
        std::fs::create_dir_all(&self.reports)
            .with_context(|| format!("creating {}", self.reports.display()))?;
        let canonical = state.canonical().table.to_records();
        let mut saved = Vec::new();
        for (name, value) in [
            ("canonical.json", &canonical),
            ("facts.json", &state.manifest),
        ] {
            let path = self.reports.join(name);
            let text = serde_json::to_string_pretty(value)? + "\n";
            std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
            saved.push(rel_to(&self.root, &path));
        }
        Ok(json!({ "saved": saved }))
    }
}

/// Facts shown on the Facts card, in this order, when present.
const HEADLINE: &[&str] = &[
    "kpi.total_inventory_value",
    "kpi.total_issued_qty",
    "kpi.total_cogs",
    "kpi.sku_count",
    "kpi.dead_stock_sku_count",
    "variance.total_delta",
];

/// The CLI passes tables between steps as JSON files. Doing the same here keeps
/// every number identical to what `invrep normalize | merge | facts` produces.
/// What the CLI's file hop between two steps (`to_records`, write JSON, read it,
/// `from_records`) does to a table, done in place without building the JSON,
/// which at 240k rows would take longer than the step itself. Ints and nulls
/// pass through, floats are rounded to 6 decimals, and text is parsed again, so
/// "007" becomes 7 and "NA" becomes null exactly as in the CLI. The test
/// `direct_hop_equals_the_json_round_trip` holds it to the real round trip.
fn cli_hop(t: Table) -> Table {
    if t.rows.is_empty() {
        return Table::new(Vec::new()); // `[]` has no keys to read columns from
    }
    // A JSON object keeps one key per name: the first position, the last value.
    let mut columns: Vec<String> = Vec::with_capacity(t.columns.len());
    let mut source: Vec<usize> = Vec::with_capacity(t.columns.len());
    for (i, name) in t.columns.iter().enumerate() {
        match columns.iter().position(|c| c == name) {
            Some(at) => source[at] = i,
            None => {
                columns.push(name.clone());
                source.push(i);
            }
        }
    }
    let width = columns.len();
    let rows = if source.iter().copied().eq(0..t.columns.len()) {
        t.rows
            .into_iter()
            .map(|mut row| {
                row.resize(width, Value::Null);
                row.into_iter().map(hop_value).collect()
            })
            .collect()
    } else {
        t.rows
            .iter()
            .map(|row| {
                source
                    .iter()
                    .map(|&i| row.get(i).cloned().map_or(Value::Null, hop_value))
                    .collect()
            })
            .collect()
    };
    Table { columns, rows }
}

/// One cell through `Value::to_json` and back through `Table::from_records`.
fn hop_value(v: Value) -> Value {
    match v {
        Value::Float(f) => {
            let rounded = round6(f);
            if rounded.is_finite() {
                Value::Float(rounded)
            } else {
                Value::Null // serde_json writes a non-finite number as null
            }
        }
        Value::Text(s) => Value::parse(&s),
        other => other,
    }
}

fn ms(clock: Instant) -> f64 {
    (clock.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn rel_to(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

fn number<T: std::str::FromStr>(q: &HashMap<String, String>, key: &str, default: T) -> Result<T> {
    match q.get(key) {
        None => Ok(default),
        Some(v) => v
            .parse()
            .map_err(|_| anyhow!("`{key}` must be a whole number, got `{v}`")),
    }
}

/// governance.yaml's `allowed_read_paths`, canonicalized. Falls back to the
/// documented defaults when the file or the key is missing.
fn allowed_read_paths(root: &Path) -> Vec<PathBuf> {
    let text =
        std::fs::read_to_string(root.join("data/config/governance.yaml")).unwrap_or_default();
    let mut listed = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let content = line.split('#').next().unwrap_or("").trim_end();
        if content.trim().is_empty() {
            continue;
        }
        if content.starts_with("allowed_read_paths:") {
            inside = true;
        } else if inside {
            match content.trim_start().strip_prefix("- ") {
                Some(item) => listed.push(item.trim().trim_matches('"').to_string()),
                None => inside = false,
            }
        }
    }
    if listed.is_empty() {
        listed = ["data/samples", "data/mappings", "data/config", "reports"]
            .map(String::from)
            .to_vec();
    }
    listed
        .iter()
        .filter_map(|dir| root.join(dir).canonicalize().ok())
        .collect()
}

// ------------------------------------------------------------------ quality

/// The defects a profile reports, in the form the GUI lists them.
struct Checks {
    issues: u64,
    outliers: u64,
    flags: Vec<J>,
}

impl Checks {
    fn of(profile: &J) -> Checks {
        let rows = profile["rows"].as_u64().unwrap_or(0);
        let mut c = Checks {
            issues: 0,
            outliers: 0,
            flags: Vec::new(),
        };
        let duplicates = profile["duplicate_rows"].as_u64().unwrap_or(0);
        c.add(None, "duplicate", duplicates);
        for col in profile["column_quality"].as_array().into_iter().flatten() {
            let name = col["name"].as_str().unwrap_or("");
            let nulls = col["null_count"].as_u64().unwrap_or(0);
            if nulls > 0 && nulls == rows {
                c.add(Some(name), "empty", nulls);
            } else {
                c.add(Some(name), "null", nulls);
            }
            if col["mixed_type"].as_bool() == Some(true) {
                let types = &col["type_counts"];
                let numeric =
                    types["int"].as_u64().unwrap_or(0) + types["float"].as_u64().unwrap_or(0);
                let text = types["text"].as_u64().unwrap_or(0);
                c.add(Some(name), "mixed", numeric.min(text));
            }
            c.add(
                Some(name),
                "negative",
                col["numeric_summary"]["negative_count"]
                    .as_u64()
                    .unwrap_or(0),
            );
            c.add(
                Some(name),
                "outlier",
                col["outlier_count"].as_u64().unwrap_or(0),
            );
        }
        c
    }

    fn add(&mut self, column: Option<&str>, kind: &str, count: u64) {
        if count == 0 {
            return;
        }
        match kind {
            "outlier" => self.outliers += count,
            "empty" => {}
            _ => self.issues += count,
        }
        self.flags
            .push(json!({ "column": column, "kind": kind, "count": count }));
    }
}

impl TableRun {
    #[allow(clippy::too_many_arguments)]
    fn new(
        key: String,
        name: String,
        csv: bool,
        table: Table,
        structure: &J,
        profile: &J,
        checks: Checks,
        sensitive: Vec<String>,
    ) -> TableRun {
        let empty = Vec::new();
        let shapes = structure["columns"].as_array().unwrap_or(&empty);
        let columns: Vec<J> = profile["column_quality"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .zip(shapes)
            .map(|(quality, shape)| {
                let mut merged = quality.clone();
                merged["inferred_type"] = shape["inferred_type"].clone();
                merged["sample"] = shape["sample"].clone();
                merged
            })
            .collect();
        let quality = json!({
            "key": key,
            "name": name,
            "rows": profile["rows"],
            "columns": profile["columns"],
            "duplicate_rows": profile["duplicate_rows"],
            "issues": checks.issues,
            "outliers": checks.outliers,
            "flags": checks.flags,
            "sensitive": sensitive,
            "column_quality": columns,
        });
        TableRun {
            key,
            name,
            csv,
            table,
            quality,
            sensitive,
        }
    }
}

/// One row behind a defect; `same_as` points a duplicate at its first copy.
struct RowMatch {
    row: usize,
    same_as: Option<usize>,
}

/// The rows behind one profile flag, using the profile's own rules.
fn find_rows(t: &Table, issue: &str, column: Option<usize>) -> Result<Vec<RowMatch>> {
    let hit = |row: usize| RowMatch { row, same_as: None };
    if issue == "all" {
        return Ok((0..t.nrows()).map(hit).collect());
    }
    if issue == "duplicate" {
        use std::collections::hash_map::Entry;
        let mut first: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::new();
        for (i, row) in t.rows.iter().enumerate() {
            match first.entry(qc::row_key(row)) {
                Entry::Occupied(seen) => out.push(RowMatch {
                    row: i,
                    same_as: Some(*seen.get()),
                }),
                Entry::Vacant(slot) => {
                    slot.insert(i);
                }
            }
        }
        return Ok(out);
    }
    let c = column.ok_or_else(|| anyhow!("`{issue}` needs a column"))?;
    let cell = |row: &Vec<Value>| row.get(c).cloned().unwrap_or(Value::Null);
    let numbers: Vec<f64> = t.rows.iter().filter_map(|r| cell(r).as_f64()).collect();
    let keep: Box<dyn Fn(&Value) -> bool> = match issue {
        "null" | "empty" => Box::new(Value::is_null),
        "mixed" => {
            let text = t
                .rows
                .iter()
                .filter(|r| matches!(cell(r), Value::Text(_)))
                .count();
            // The stray type is the rarer one; on a tie, text is the stray.
            if numbers.len() >= text {
                Box::new(|v: &Value| matches!(v, Value::Text(_)))
            } else {
                Box::new(|v: &Value| v.as_f64().is_some())
            }
        }
        "negative" => Box::new(|v: &Value| v.as_f64().is_some_and(|x| x < 0.0)),
        "outlier" => match qc::iqr_fences(&numbers) {
            Some(fences) => {
                Box::new(move |v: &Value| v.as_f64().is_some_and(|x| fences.is_outlier(x)))
            }
            None => Box::new(|_: &Value| false),
        },
        other => bail!("unknown issue `{other}`"),
    };
    Ok(t.rows
        .iter()
        .enumerate()
        .filter(|(_, r)| keep(&cell(r)))
        .map(|(i, _)| hit(i))
        .collect())
}

// ------------------------------------------------------------------- http

/// GUI files, embedded so the binary is all a data engineer needs.
const ASSETS: &[(&str, &str, &str)] = &[
    (
        "index.html",
        "text/html; charset=utf-8",
        include_str!("../../gui/index.html"),
    ),
    (
        "app.css",
        "text/css; charset=utf-8",
        include_str!("../../gui/app.css"),
    ),
    (
        "app.js",
        "text/javascript; charset=utf-8",
        include_str!("../../gui/app.js"),
    ),
    (
        "i18n.js",
        "text/javascript; charset=utf-8",
        include_str!("../../gui/i18n.js"),
    ),
];

const MAX_BODY: usize = 1 << 20;
const MAX_LINE: u64 = 8 * 1024;
const MAX_HEADERS: usize = 64;

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpError {
    status: u16,
    message: String,
}

fn bad(message: &str) -> HttpError {
    HttpError {
        status: 400,
        message: message.to_string(),
    }
}

fn read_request(stream: impl Read) -> std::result::Result<Request, HttpError> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    read_line(&mut reader, &mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| bad("empty request"))?
        .to_string();
    let target = parts.next().ok_or_else(|| bad("no request target"))?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let request_path = percent_decode(path);
    let query = parse_query(query);

    let mut headers = HashMap::new();
    loop {
        line.clear();
        read_line(&mut reader, &mut line)?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if headers.len() == MAX_HEADERS {
            return Err(bad("too many headers"));
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let length: usize = match headers.get("content-length") {
        Some(v) => v.parse().map_err(|_| bad("bad Content-Length"))?,
        None => 0,
    };
    if length > MAX_BODY {
        return Err(HttpError {
            status: 413,
            message: "request body over 1 MB".to_string(),
        });
    }
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .map_err(|_| bad("request body shorter than Content-Length"))?;
    Ok(Request {
        method,
        path: request_path,
        query,
        headers,
        body,
    })
}

fn read_line(reader: &mut impl BufRead, line: &mut String) -> std::result::Result<(), HttpError> {
    let n = reader
        .take(MAX_LINE)
        .read_line(line)
        .map_err(|_| bad("unreadable request"))?;
    if n == 0 || !line.ends_with('\n') {
        return Err(bad("incomplete request"));
    }
    Ok(())
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = match bytes[i] {
            b'+' => Some((b' ', 1)),
            b'%' => bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .map(|b| (b, 3)),
            _ => None,
        };
        let (byte, used) = decoded.unwrap_or((bytes[i], 1));
        out.push(byte);
        i += used;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct Response {
    status: u16,
    content_type: &'static str,
    cache: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: &J) -> Response {
        Response {
            status,
            content_type: "application/json; charset=utf-8",
            cache: "no-store",
            body: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    fn error(status: u16, message: &str) -> Response {
        Response::json(status, &json!({ "error": message }))
    }
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                   connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

fn write_response(mut out: impl Write, r: &Response) -> std::io::Result<()> {
    let reason = match r.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    write!(
        out,
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: {CSP}\r\n\r\n",
        r.status,
        r.content_type,
        r.body.len(),
        r.cache
    )?;
    out.write_all(&r.body)?;
    out.flush()
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    fn app() -> App {
        App::new(&repo(), Path::new("data/config/pipeline.json"), None, 8770).unwrap()
    }

    fn request(method: &str, path: &str, host: &str, origin: Option<&str>, body: &str) -> Request {
        let mut raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n",
            body.len()
        );
        if let Some(o) = origin {
            raw.push_str(&format!("Origin: {o}\r\n"));
        }
        raw.push_str("\r\n");
        raw.push_str(body);
        read_request(raw.as_bytes()).ok().expect("a valid request")
    }

    fn get(app: &App, path: &str) -> (u16, J) {
        let r = app.handle(&request("GET", path, "127.0.0.1:8770", None, ""));
        (r.status, serde_json::from_slice(&r.body).unwrap_or(J::Null))
    }

    #[test]
    fn direct_hop_equals_the_json_round_trip() {
        use Value::{Float, Int, Null, Text};
        let text = |s: &str| Text(s.to_string());
        let cases = [
            Table {
                columns: vec!["a".into(), "b".into(), "c".into()],
                rows: vec![
                    vec![Int(7), text("007"), Float(1.234_567_89)],
                    vec![text(" NA "), text("1,234.5"), Float(f64::MAX)],
                    vec![Float(f64::NAN), text("-"), Float(-0.0)],
                    vec![text("x")],                             // short row
                    vec![Null, Int(-3), text(" Tea "), Int(99)], // long row
                ],
            },
            Table {
                columns: vec!["a".into(), "b".into(), "a".into()], // repeated name
                rows: vec![vec![Int(1), Int(2), Int(3)], vec![text("4")]],
            },
            Table::new(vec!["a".into(), "b".into()]), // no rows
        ];
        for table in cases {
            let text = serde_json::to_string(&table.to_records()).unwrap();
            let want = Table::from_records(&serde_json::from_str(&text).unwrap()).unwrap();
            let got = cli_hop(table.clone());
            assert_eq!(got.columns, want.columns, "{table:?}");
            assert_eq!(got.rows, want.rows, "{table:?}");
        }
    }

    fn ran() -> (App, J) {
        let app = app();
        let r = app.handle(&request("POST", "/api/run", "127.0.0.1:8770", None, "{}"));
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let summary = serde_json::from_slice(&r.body).unwrap();
        (app, summary)
    }

    #[test]
    fn parses_request_line_query_headers_and_body() {
        let r = request(
            "POST",
            "/api/rows?table=0&column=qty%20in&x=a+b",
            "127.0.0.1:8770",
            None,
            "{\"a\":1}",
        );
        assert_eq!(r.method, "POST");
        assert_eq!(r.path, "/api/rows");
        assert_eq!(r.query["column"], "qty in");
        assert_eq!(r.query["x"], "a b");
        assert_eq!(r.headers["host"], "127.0.0.1:8770");
        assert_eq!(r.body, b"{\"a\":1}");
    }

    #[test]
    fn rejects_oversized_and_truncated_requests() {
        let big = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(read_request(big.as_bytes()).err().unwrap().status, 413);
        let short = "POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc";
        assert_eq!(read_request(short.as_bytes()).err().unwrap().status, 400);
        assert_eq!(
            read_request(&b"GET / HTTP/1.1\r\n"[..])
                .err()
                .unwrap()
                .status,
            400
        );
    }

    #[test]
    fn only_our_own_host_and_origin_get_through() {
        let app = app();
        let foreign = app.handle(&request(
            "GET",
            "/api/config",
            "evil.example:8770",
            None,
            "",
        ));
        assert_eq!(foreign.status, 403);
        let rebinding = app.handle(&request("GET", "/", "attacker.test", None, ""));
        assert_eq!(rebinding.status, 403);
        let cross_site = app.handle(&request(
            "POST",
            "/api/run",
            "127.0.0.1:8770",
            Some("http://evil.example"),
            "{}",
        ));
        assert_eq!(cross_site.status, 403);
        let same_site = app.handle(&request("GET", "/", "localhost:8770", None, ""));
        assert_eq!(same_site.status, 200);
        assert!(String::from_utf8_lossy(&same_site.body).contains("<html"));
    }

    #[test]
    fn path_guard_keeps_reads_inside_allowed_folders() {
        let app = app();
        assert!(app.resolve("data/samples/source_hn.csv").is_ok());
        let outside = app.resolve("engine/Cargo.toml").err().unwrap();
        assert!(format!("{outside:#}").contains("outside the folders"));
        let climbing = app
            .resolve("data/samples/../../engine/Cargo.toml")
            .err()
            .unwrap();
        assert!(format!("{climbing:#}").contains("outside the folders"));
        assert!(app.resolve("data/samples/missing.csv").is_err());
    }

    #[test]
    fn run_on_samples_matches_the_cli_numbers() {
        let (app, s) = ran();
        assert_eq!(s["sources"][0]["ingest"]["rows"], 19);
        assert_eq!(s["sources"][1]["ingest"]["rows"], 9);
        assert_eq!(s["merge"]["rows_in"], 28);
        assert_eq!(s["merge"]["rows_out"], 27);
        assert_eq!(s["merge"]["removed"], 1);
        assert_eq!(s["facts"]["count"], 24);
        assert_eq!(s["facts"]["headline"][0]["id"], "kpi.total_inventory_value");
        assert_eq!(s["facts"]["headline"][0]["value"], 10098.0);
        // HN: 1 duplicate + 1 text cell + 1 empty cell.
        assert_eq!(s["sources"][0]["profile"]["issues"], 3);

        let (status, manifest) = get(&app, "/api/facts");
        assert_eq!(status, 200);
        assert_eq!(manifest["facts"]["variance.total_delta"]["value"], 122.0);
    }

    #[test]
    fn drill_down_lists_the_rows_behind_each_flag() {
        let (app, _) = ran();
        let (_, mixed) = get(&app, "/api/rows?table=0&issue=mixed&column=qty_in");
        assert_eq!(mixed["total"], 1);
        let qty_in = mixed["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == "qty_in")
            .unwrap();
        assert_eq!(mixed["rows"][0]["values"][qty_in], "pending");
        assert_eq!(
            mixed["rows"][0]["line"],
            mixed["rows"][0]["row"].as_u64().unwrap() + 1
        );

        let (_, nulls) = get(&app, "/api/rows?table=0&issue=null&column=qty_out");
        assert_eq!(nulls["total"], 1);

        let (_, dups) = get(&app, "/api/rows?table=0&issue=duplicate");
        assert_eq!(dups["total"], 1);
        assert!(
            dups["rows"][0]["same_as"].as_u64().unwrap() < dups["rows"][0]["row"].as_u64().unwrap()
        );

        let (_, all) = get(&app, "/api/rows?table=canonical&offset=20&limit=5");
        assert_eq!(all["total"], 27);
        assert_eq!(all["rows"].as_array().unwrap().len(), 5);
        assert_eq!(all["rows"][0]["row"], 21);
        assert_eq!(all["sensitive"], json!(["unit_cost"]));

        let (status, err) = get(&app, "/api/rows?table=0&issue=mixed&column=nope");
        assert_eq!(status, 400);
        assert!(err["error"].as_str().unwrap().contains("nope"));
    }

    #[test]
    fn outlier_rows_agree_with_the_profile_count() {
        let (app, _) = ran();
        let (_, quality) = get(&app, "/api/quality?table=canonical");
        for col in quality["column_quality"].as_array().unwrap() {
            let name = col["name"].as_str().unwrap();
            let (_, rows) = get(
                &app,
                &format!("/api/rows?table=canonical&issue=outlier&column={name}"),
            );
            assert_eq!(rows["total"], col["outlier_count"], "{name}");
        }
    }

    #[test]
    fn save_writes_the_cli_files() {
        let (mut app, _) = ran();
        let dir = std::env::temp_dir().join(format!("invrep-serve-save-{}", std::process::id()));
        app.reports = dir.clone();
        let r = app.handle(&request("POST", "/api/save", "127.0.0.1:8770", None, ""));
        assert_eq!(r.status, 200);
        let facts: J =
            serde_json::from_str(&std::fs::read_to_string(dir.join("facts.json")).unwrap())
                .unwrap();
        assert_eq!(facts["count"], 24);
        let rows: J =
            serde_json::from_str(&std::fs::read_to_string(dir.join("canonical.json")).unwrap())
                .unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 27);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn asks_for_a_run_before_showing_results() {
        let app = app();
        let (status, err) = get(&app, "/api/quality?table=0");
        assert_eq!(status, 400);
        assert_eq!(err["error"], "run the pipeline first");
    }
}
