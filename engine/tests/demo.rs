//! Demo test for the `invrep` engine, in one file.
//!
//! * `kit`: the objects a test talks to. Their fields are private, so a test can
//!   only call methods. How a process is started, where project files live and
//!   what the engine's JSON looks like are each known to exactly one type.
//! * `guarantees`: what a data engineer relies on. These must always pass.
//! * `known_gaps`: defects that exist today. Each test passes while its defect is
//!   present and fails once it is fixed; then rewrite it to assert the correct
//!   behaviour and move it to `guarantees`.
//!
//! ```text
//! cargo test --test demo -- --nocapture    everything, with the scale timing
//! cargo test --test demo guarantees        guarantees only
//! cargo test --test demo known_gaps        known gaps only
//! INVREP_DEMO_SKUS=10000                   bigger scale run (default 1000 SKUs = 24,000 rows)
//! ```

mod kit {
    //! | Type           | Knows                                                    |
    //! |----------------|----------------------------------------------------------|
    //! | `Project`      | where the shipped samples, mappings and templates live   |
    //! | `Engine`       | the `invrep` command line, one method per subcommand     |
    //! | `Scenario`     | the what-if flags of `forecast`                          |
    //! | `Run`          | one finished call: exit code, stdout, stderr             |
    //! | `Lab`          | one test's engine and scratch folder; multi-step flows   |
    //! | `HnSource`     | the Hanoi CSV export layout                              |
    //! | `ScaleDataset` | a generated dataset and its independently computed totals |
    //! | `Server`       | `invrep serve` (the GUI) over plain HTTP                 |
    //! | `Rows`, `Manifest`, `Analysis`, `Profile`, `Verdict`, `Summary`, `Record` |
    //! |                | the shape of each kind of engine output                  |

    use serde_json::Value;
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdout, Command, Stdio};

    // ------------------------------------------------------------------ project

    /// The files the project ships. Tests ask for a file by meaning; only this
    /// type knows the folder layout.
    pub struct Project;

    impl Project {
        pub fn hn_source() -> PathBuf {
            Self::path("data/samples/source_hn.csv")
        }

        pub fn sg_source() -> PathBuf {
            Self::path("data/samples/source_sg.json")
        }

        pub fn hn_map() -> PathBuf {
            Self::path("data/mappings/map_hn.json")
        }

        pub fn sg_map() -> PathBuf {
            Self::path("data/mappings/map_sg.json")
        }

        pub fn plan() -> PathBuf {
            Self::path("data/config/plan.csv")
        }

        pub fn template(name: &str) -> PathBuf {
            Self::path(&format!(
                "skill/inventory-report/references/report-templates/{name}"
            ))
        }

        fn path(relative: &str) -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join(relative)
        }
    }

    // ------------------------------------------------------------------- engine

    /// The `invrep` binary, run as a separate process exactly as Claude Code or a
    /// shell script runs it. Only `Lab` creates one.
    pub struct Engine {
        exe: PathBuf,
    }

    impl Engine {
        fn new() -> Engine {
            Engine {
                exe: PathBuf::from(env!("CARGO_BIN_EXE_invrep")),
            }
        }

        pub fn ingest(&self, source: &Path) -> Run {
            self.command("ingest").arg(source).run()
        }

        pub fn profile(&self, source: &Path) -> Run {
            self.command("profile").arg(source).run()
        }

        pub fn normalize(&self, source: &Path, map: &Path) -> Run {
            self.command("normalize")
                .arg(source)
                .arg("--map")
                .arg(map)
                .run()
        }

        /// Union of the inputs, in the order given.
        pub fn merge(&self, inputs: &[&Path]) -> Run {
            self.merge_command(inputs).run()
        }

        /// Union of the inputs with exact duplicate rows removed.
        pub fn merge_dedup(&self, inputs: &[&Path]) -> Run {
            self.merge_command(inputs).arg("--dedup").run()
        }

        pub fn aggregate(&self, data: &Path, by: &str) -> Run {
            self.command("aggregate")
                .arg(data)
                .arg("--by")
                .arg(by)
                .run()
        }

        pub fn decompose(&self, data: &Path) -> Run {
            self.command("decompose").arg(data).run()
        }

        /// Pareto ranking by the default measure (issued quantity).
        pub fn pareto(&self, data: &Path) -> Run {
            self.command("pareto").arg(data).run()
        }

        pub fn pareto_by(&self, data: &Path, measure: &str) -> Run {
            self.command("pareto")
                .arg(data)
                .arg("--measure")
                .arg(measure)
                .run()
        }

        pub fn forecast(&self, data: &Path, scenario: &Scenario) -> Run {
            scenario.apply(self.command("forecast").arg(data)).run()
        }

        pub fn facts(&self, data: &Path) -> Run {
            self.command("facts").arg(data).run()
        }

        /// Facts including actual-vs-plan variance.
        pub fn facts_with_plan(&self, data: &Path, plan: &Path) -> Run {
            self.command("facts")
                .arg(data)
                .arg("--plan")
                .arg(plan)
                .run()
        }

        /// The anti-hallucination gate: exit 2 when the report cites an unknown fact.
        pub fn verify(&self, facts: &Path, report: &Path) -> Run {
            self.command("verify")
                .arg("--facts")
                .arg(facts)
                .arg("--report")
                .arg(report)
                .run()
        }

        pub fn render(&self, facts: &Path, report: &Path) -> Run {
            self.command("render")
                .arg("--facts")
                .arg(facts)
                .arg("--report")
                .arg(report)
                .run()
        }

        fn merge_command(&self, inputs: &[&Path]) -> Invocation<'_> {
            inputs
                .iter()
                .fold(self.command("merge"), |command, input| command.arg(input))
        }

        fn command(&self, subcommand: &str) -> Invocation<'_> {
            Invocation {
                exe: &self.exe,
                args: vec![subcommand.into()],
            }
        }
    }

    /// A command line being assembled. Tests never see one.
    struct Invocation<'e> {
        exe: &'e Path,
        args: Vec<OsString>,
    }

    impl Invocation<'_> {
        fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
            self.args.push(arg.as_ref().to_os_string());
            self
        }

        fn run(self) -> Run {
            let out = Command::new(self.exe)
                .args(&self.args)
                .output()
                .expect("spawn invrep");
            Run {
                code: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            }
        }
    }

    /// A what-if for `forecast`. `Scenario::base()` uses the engine's defaults.
    #[derive(Default)]
    pub struct Scenario {
        options: Vec<(&'static str, String)>,
    }

    impl Scenario {
        pub fn base() -> Scenario {
            Scenario::default()
        }

        pub fn growth_pct(self, pct: f64) -> Scenario {
            self.with("--growth-pct", pct)
        }

        pub fn lead_time_days(self, days: u32) -> Scenario {
            self.with("--lead-time-days", days)
        }

        pub fn safety_stock(self, units: u32) -> Scenario {
            self.with("--safety-stock", units)
        }

        pub fn method(self, name: &str) -> Scenario {
            self.with("--method", name)
        }

        fn with(mut self, flag: &'static str, value: impl ToString) -> Scenario {
            self.options.push((flag, value.to_string()));
            self
        }

        fn apply<'e>(&self, command: Invocation<'e>) -> Invocation<'e> {
            self.options
                .iter()
                .fold(command, |c, (flag, value)| c.arg(flag).arg(value))
        }
    }

    // ---------------------------------------------------------------------- run

    /// One finished engine call.
    pub struct Run {
        code: i32,
        stdout: String,
        stderr: String,
    }

    impl Run {
        pub fn code(&self) -> i32 {
            self.code
        }

        pub fn stdout(&self) -> &str {
            &self.stdout
        }

        pub fn stderr(&self) -> &str {
            &self.stderr
        }

        /// Assert the call succeeded, then hand it back.
        pub fn ok(self) -> Run {
            assert_eq!(
                self.code, 0,
                "invrep failed (exit {}):\n{}",
                self.code, self.stderr
            );
            self
        }

        /// Assert the call failed in a way a user can act on: exit 1, an `error:`
        /// line that names the problem, and no panic.
        pub fn expect_clean_error(&self, case: &str, needle: &str) {
            assert_eq!(
                self.code, 1,
                "{case}: expected exit 1, got {}\n{}",
                self.code, self.stderr
            );
            assert!(self.stderr.starts_with("error:"), "{case}: {}", self.stderr);
            assert!(
                self.stderr.contains(needle),
                "{case}: `{needle}` not in {}",
                self.stderr
            );
            assert!(
                !self.stderr.contains("panicked"),
                "{case} panicked: {}",
                self.stderr
            );
        }

        /// `normalize` output.
        pub fn rows(&self) -> Rows {
            Rows::from_json(self.json())
        }

        /// `facts` output.
        pub fn manifest(&self) -> Manifest {
            Manifest(self.json())
        }

        /// `decompose`, `pareto` or `forecast` output.
        pub fn analysis(&self) -> Analysis {
            Analysis(self.json())
        }

        /// `profile` output.
        pub fn profile(&self) -> Profile {
            Profile(self.json())
        }

        /// `verify` output.
        pub fn verdict(&self) -> Verdict {
            Verdict(self.json())
        }

        /// `ingest` or `aggregate` output.
        pub fn summary(&self) -> Summary {
            Summary(self.json())
        }

        fn json(&self) -> Value {
            serde_json::from_str(&self.stdout)
                .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{}", self.stdout))
        }
    }

    // ---------------------------------------------------------------------- lab

    /// One test's bench: an engine and a scratch folder that is deleted when the
    /// test ends. Multi-step flows live here so a test states only its intent.
    pub struct Lab {
        engine: Engine,
        workspace: Workspace,
    }

    impl Lab {
        pub fn new(name: &str) -> Lab {
            Lab {
                engine: Engine::new(),
                workspace: Workspace::create(name),
            }
        }

        pub fn engine(&self) -> &Engine {
            &self.engine
        }

        /// A path in the scratch folder; the file need not exist.
        pub fn file(&self, name: &str) -> PathBuf {
            self.workspace.path(name)
        }

        pub fn write(&self, name: &str, text: &str) -> PathBuf {
            self.workspace.write(name, text)
        }

        /// `invrep ... > name`: assert the call succeeded and keep its output.
        pub fn keep(&self, name: &str, run: Run) -> PathBuf {
            self.write(name, run.ok().stdout())
        }

        /// Write a source file in the Hanoi export layout.
        pub fn source(&self, name: &str, source: &HnSource) -> PathBuf {
            self.write(name, &source.to_csv())
        }

        /// Write a Hanoi source and normalize it: `<name>.csv` -> `<name>.json`.
        pub fn canonical(&self, name: &str, source: &HnSource) -> PathBuf {
            let csv = self.source(&format!("{name}.csv"), source);
            let run = self.engine.normalize(&csv, &Project::hn_map());
            self.keep(&format!("{name}.json"), run)
        }

        /// Both shipped sources, normalized and merged with dedup, as
        /// run_pipeline.ps1 does.
        pub fn sample_canonical(&self) -> PathBuf {
            let hn = self.keep(
                "hn.json",
                self.engine
                    .normalize(&Project::hn_source(), &Project::hn_map()),
            );
            let sg = self.keep(
                "sg.json",
                self.engine
                    .normalize(&Project::sg_source(), &Project::sg_map()),
            );
            self.keep("canonical.json", self.engine.merge_dedup(&[&hn, &sg]))
        }

        /// The full facts manifest for the shipped samples, plan included.
        pub fn sample_facts(&self) -> PathBuf {
            let canonical = self.sample_canonical();
            let run = self.engine.facts_with_plan(&canonical, &Project::plan());
            self.keep("facts.json", run)
        }
    }

    /// A folder under the system temp dir, removed on drop. Only `Lab` holds one.
    struct Workspace {
        dir: PathBuf,
    }

    impl Workspace {
        fn create(name: &str) -> Workspace {
            let dir =
                std::env::temp_dir().join(format!("invrep-demo-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create workspace");
            Workspace { dir }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.join(name)
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.path(name);
            fs::write(&path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
            path
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    // ------------------------------------------------------------- source files

    /// An export in the Hanoi warehouse's CSV layout, which map_hn.json reads.
    pub struct HnSource {
        rows: Vec<String>,
    }

    impl HnSource {
        const HEADER: &'static str =
            "month,sku,name,cat,wh,qty_open,qty_in,qty_out,qty_close,unit,cost";

        pub fn with_rows(rows: &[&str]) -> HnSource {
            HnSource {
                rows: rows.iter().map(|r| r.to_string()).collect(),
            }
        }

        /// One file with every defect a real warehouse export tends to have.
        pub fn messy() -> HnSource {
            HnSource::with_rows(&[
                "2026-08,SKU101,Green Tea,Beverage,HN,100,50,40,110,pcs,4",
                "2026-08,SKU102,Iced Coffee,Beverage,HN,10,0,30,-20,pcs,9", // negative stock
                "2026-08,SKU103,Seaweed,Snack,HN,20,30,12 pcs,38,pcs,7",    // text in a number
                "2026-13,SKU104,Dumplings,Frozen,HN,5,10,5,10,pcs,15",      // month 13
                "Aug 2026,SKU105,\"Bánh quy, bơ\",Snack,HN,30,10,10,30,pcs,6", // free-text date
                "2026-08,SKU106,Soda Crate,Beverage,HN,2,1,1,2,case,48",    // unmapped unit
                "2026-08,SKU107,Juice Pack,Beverage,HN,50,50,50,999,pcs,5", // does not balance
                "2026-08,,Mystery Item,Snack,HN,1,1,1,1,pcs,1",             // blank SKU
                "2026-08,SKU108,Short Row,Snack,HN,10",                     // short row
            ])
        }

        fn to_csv(&self) -> String {
            let mut csv = String::from(Self::HEADER);
            for row in &self.rows {
                csv.push('\n');
                csv.push_str(row);
            }
            csv.push('\n');
            csv
        }
    }

    /// A deterministic, balanced dataset of any size, whose totals are computed
    /// here, independently of the engine: SKUs x {HN, SG} x 12 months of 2025.
    /// One SKU in ten is counted in boxes of 12; every 50th SKU never sells.
    pub struct ScaleDataset {
        source: HnSource,
        skus: usize,
        issued: i64,
        value: i64,
        cogs: i64,
        dead: usize,
    }

    impl ScaleDataset {
        /// Size from INVREP_DEMO_SKUS; default 1000 SKUs (24,000 rows).
        pub fn from_env() -> ScaleDataset {
            let skus = std::env::var("INVREP_DEMO_SKUS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1000);
            ScaleDataset::generate(skus)
        }

        pub fn source(&self) -> &HnSource {
            &self.source
        }

        pub fn skus(&self) -> usize {
            self.skus
        }

        pub fn rows(&self) -> usize {
            self.source.rows.len()
        }

        pub fn issued_qty(&self) -> f64 {
            self.issued as f64
        }

        pub fn inventory_value(&self) -> f64 {
            self.value as f64
        }

        pub fn cogs(&self) -> f64 {
            self.cogs as f64
        }

        pub fn dead_stock_skus(&self) -> f64 {
            self.dead as f64
        }

        fn generate(skus: usize) -> ScaleDataset {
            let categories = ["Beverage", "snacks", "beverages", "Snack", "Household"];
            let mut rng = Lcg(0x5eed);
            let mut rows = Vec::with_capacity(skus * 24);
            let (mut issued, mut value, mut cogs, mut dead) = (0, 0, 0, 0);
            for i in 0..skus {
                let (factor, unit) = if i % 10 == 3 { (12, "box") } else { (1, "pcs") };
                let cost = rng.between(1, 40) * factor; // per box when boxed: cost / 12 stays exact
                let never_sells = i % 50 == 0;
                let category = categories[i % categories.len()];
                let mut sku_issued = 0;
                for wh in ["HN", "SG"] {
                    let mut open = rng.between(20, 200);
                    for month in 1..=12 {
                        let received = rng.between(0, 150);
                        let out = if never_sells {
                            0
                        } else {
                            rng.between(0, open + received)
                        };
                        let close = open + received - out;
                        rows.push(format!(
                            "2025-{month:02},SKU{i:05},Item {i},{category},{wh},\
                             {open},{received},{out},{close},{unit},{cost}"
                        ));
                        issued += out * factor;
                        value += close * cost;
                        cogs += out * cost;
                        sku_issued += out;
                        open = close;
                    }
                }
                if sku_issued == 0 {
                    dead += 1;
                }
            }
            ScaleDataset {
                source: HnSource { rows },
                skus,
                issued,
                value,
                cogs,
                dead,
            }
        }
    }

    /// Linear congruential generator: the same seed gives the same data anywhere.
    struct Lcg(u64);

    impl Lcg {
        fn between(&mut self, lo: i64, hi: i64) -> i64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            lo + ((self.0 >> 33) % ((hi - lo + 1) as u64)) as i64
        }
    }

    // ---------------------------------------------------------- engine output

    /// A read-only view of one JSON value in engine output. A missing or
    /// mistyped field panics with the field's name, so a failure says what broke.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Record<'a>(&'a Value);

    impl<'a> Record<'a> {
        pub fn num(self, key: &str) -> f64 {
            self.field(key)
                .as_f64()
                .unwrap_or_else(|| panic!("`{key}` is not a number in {}", self.excerpt()))
        }

        pub fn text(self, key: &str) -> &'a str {
            self.field(key)
                .as_str()
                .unwrap_or_else(|| panic!("`{key}` is not text in {}", self.excerpt()))
        }

        pub fn flag(self, key: &str) -> bool {
            self.field(key)
                .as_bool()
                .unwrap_or_else(|| panic!("`{key}` is not true/false in {}", self.excerpt()))
        }

        /// True when `key` holds exactly this text. Never panics.
        pub fn has(self, key: &str, text: &str) -> bool {
            self.field(key).as_str() == Some(text)
        }

        pub fn get(self, key: &str) -> Record<'a> {
            Record(self.field(key))
        }

        pub fn list(self, key: &str) -> Vec<Record<'a>> {
            self.field(key)
                .as_array()
                .unwrap_or_else(|| panic!("`{key}` is not a list in {}", self.excerpt()))
                .iter()
                .map(Record)
                .collect()
        }

        fn field(self, key: &str) -> &'a Value {
            self.0.get(key).unwrap_or(&Value::Null)
        }

        fn excerpt(self) -> String {
            let text = self.0.to_string();
            match text.char_indices().nth(300) {
                Some((cut, _)) => format!("{}...", &text[..cut]),
                None => text,
            }
        }
    }

    fn read_json(path: &Path) -> Value {
        let text =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()))
    }

    /// A canonical dataset: the rows `normalize` and `merge` write.
    pub struct Rows(Vec<Value>);

    impl Rows {
        pub fn load(path: &Path) -> Rows {
            Rows::from_json(read_json(path))
        }

        pub fn count(&self) -> usize {
            self.0.len()
        }

        pub fn row(&self, index: usize) -> Record<'_> {
            Record(&self.0[index])
        }

        pub fn find(&self, matches: impl Fn(Record<'_>) -> bool) -> Option<Record<'_>> {
            self.0.iter().map(Record).find(|r| matches(*r))
        }

        fn from_json(json: Value) -> Rows {
            match json {
                Value::Array(rows) => Rows(rows),
                other => panic!("expected a list of rows, got {other}"),
            }
        }
    }

    /// The facts manifest: every figure a report may cite, with provenance.
    #[derive(Debug, PartialEq)]
    pub struct Manifest(Value);

    impl Manifest {
        pub fn load(path: &Path) -> Manifest {
            Manifest(read_json(path))
        }

        pub fn value(&self, id: &str) -> f64 {
            self.0["facts"]
                .get(id)
                .and_then(|fact| fact["value"].as_f64())
                .unwrap_or_else(|| panic!("fact `{id}` missing from manifest"))
        }

        /// The `count` the manifest states about itself.
        pub fn declared_count(&self) -> usize {
            Record(&self.0).num("count") as usize
        }

        /// Every fact as (id, record with `value` and `provenance`).
        pub fn entries(&self) -> Vec<(&str, Record<'_>)> {
            self.0["facts"]
                .as_object()
                .expect("manifest has a `facts` object")
                .iter()
                .map(|(id, fact)| (id.as_str(), Record(fact)))
                .collect()
        }
    }

    /// Output of an analysis command: its facts plus a command-specific detail.
    pub struct Analysis(Value);

    impl Analysis {
        pub fn fact(&self, id: &str) -> f64 {
            self.0["facts"]
                .as_array()
                .and_then(|facts| facts.iter().find(|f| f["id"] == id))
                .and_then(|f| f["value"].as_f64())
                .unwrap_or_else(|| panic!("fact `{id}` missing from analysis output"))
        }

        pub fn detail(&self) -> Record<'_> {
            Record(&self.0).get("detail")
        }
    }

    /// The quality profile of one source.
    pub struct Profile(Value);

    impl Profile {
        pub fn duplicate_rows(&self) -> f64 {
            Record(&self.0).num("duplicate_rows")
        }

        pub fn column(&self, name: &str) -> Record<'_> {
            Record(&self.0)
                .list("column_quality")
                .into_iter()
                .find(|c| c.has("name", name))
                .unwrap_or_else(|| panic!("column `{name}` missing from profile"))
        }
    }

    /// The gate's decision on one report draft.
    pub struct Verdict(Value);

    impl Verdict {
        pub fn passed(&self) -> bool {
            Record(&self.0).flag("pass")
        }

        pub fn unknown_citations(&self) -> Vec<&str> {
            Record(&self.0)
                .list("unknown_citations")
                .iter()
                .filter_map(|id| id.0.as_str())
                .collect()
        }

        pub fn cited_count(&self) -> f64 {
            Record(&self.0).num("cited_count")
        }

        pub fn distinct_known(&self) -> f64 {
            Record(&self.0).num("distinct_known")
        }
    }

    /// Output of `ingest` or `aggregate`, or the GUI server's run summary.
    pub struct Summary(Value);

    impl Summary {
        pub fn num(&self, key: &str) -> f64 {
            Record(&self.0).num(key)
        }

        pub fn list(&self, key: &str) -> Vec<Record<'_>> {
            Record(&self.0).list(key)
        }

        pub fn get(&self, key: &str) -> Record<'_> {
            Record(&self.0).get(key)
        }
    }

    // ------------------------------------------------------------- gui server

    /// `invrep serve` on a free port, spoken to over plain HTTP; stopped on drop.
    pub struct Server {
        child: Child,
        port: u16,
        // Held open so the server's log lines never hit a closed pipe.
        _log: BufReader<ChildStdout>,
    }

    impl Server {
        pub fn start() -> Server {
            let mut child = Command::new(env!("CARGO_BIN_EXE_invrep"))
                .args(["serve", "--port", "0", "--root"])
                .arg(Project::path("."))
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn invrep serve");
            let mut log = BufReader::new(child.stdout.take().expect("piped stdout"));
            let mut first = String::new();
            log.read_line(&mut first).expect("read the listening line");
            let port = first
                .trim()
                .rsplit(':')
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or_else(|| {
                    panic!("expected `listening on http://127.0.0.1:<port>`, got `{first}`")
                });
            Server {
                child,
                port,
                _log: log,
            }
        }

        /// GET / : the GUI page.
        pub fn page(&self) -> (u16, String) {
            self.request("GET", "/", &self.host(), "")
        }

        /// POST /api/run with the config's defaults.
        pub fn run(&self) -> Summary {
            Summary(self.json("POST", "/api/run", "{}"))
        }

        /// GET /api/facts : the manifest of the last run.
        pub fn facts(&self) -> Manifest {
            Manifest(self.json("GET", "/api/facts", ""))
        }

        /// The status a request with this Host header gets.
        pub fn status_for_host(&self, host: &str) -> u16 {
            self.request("GET", "/api/config", host, "").0
        }

        fn host(&self) -> String {
            format!("127.0.0.1:{}", self.port)
        }

        fn json(&self, method: &str, path: &str, body: &str) -> Value {
            let (status, text) = self.request(method, path, &self.host(), body);
            assert_eq!(status, 200, "{method} {path}: {text}");
            serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("{path} is not JSON ({e}): {text}"))
        }

        fn request(&self, method: &str, path: &str, host: &str, body: &str) -> (u16, String) {
            let mut stream =
                TcpStream::connect(("127.0.0.1", self.port)).expect("connect to the server");
            write!(
                stream,
                "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("send request");
            let mut raw = String::new();
            stream.read_to_string(&mut raw).expect("read response");
            let (head, payload) = raw.split_once("\r\n\r\n").expect("an HTTP response");
            let status = head
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| panic!("no status in `{head}`"));
            (status, payload.to_string())
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    pub fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{what}: got {actual}, expected {expected} (tolerance {tolerance})"
        );
    }
}

// ======================================================================= guarantees

mod guarantees {
    use super::kit::*;
    use std::time::Instant;

    /// Hand-checked figures for data/samples (both warehouses, after dedup).
    const GOLDEN: &[(&str, f64)] = &[
        ("kpi.total_inventory_value", 10098.0),
        ("kpi.total_issued_qty", 4072.0),
        ("kpi.total_cogs", 20998.0),
        ("kpi.sku_count", 6.0),
        ("kpi.period_count", 3.0),
        ("kpi.dead_stock_sku_count", 1.0),
        ("variance.total_actual", 4072.0),
        ("variance.total_plan", 3950.0),
        ("variance.total_delta", 122.0),
        ("pareto.vital_few_count", 3.0),
    ];

    #[test]
    fn pipeline_on_samples_reproduces_hand_checked_numbers() {
        let lab = Lab::new("pipeline");
        let engine = lab.engine();

        // Ingest: two formats, two shapes.
        let hn = engine.ingest(&Project::hn_source()).ok().summary();
        let sg = engine.ingest(&Project::sg_source()).ok().summary();
        assert_eq!(hn.num("rows"), 19.0);
        assert_eq!(sg.num("rows"), 9.0);

        // Profile: the defects planted in the HN export are all found.
        let profile = engine.profile(&Project::hn_source()).ok().profile();
        assert_eq!(profile.duplicate_rows(), 1.0, "duplicate SKU001 row");
        assert!(
            profile.column("qty_in").flag("mixed_type"),
            "'pending' in a number column"
        );
        assert_eq!(
            profile.column("qty_out").num("null_count"),
            1.0,
            "empty qty_out cell"
        );

        // Normalize: SG's BOX unit becomes pieces, MM/YYYY becomes YYYY-MM, labels unify.
        let sg_rows = engine
            .normalize(&Project::sg_source(), &Project::sg_map())
            .ok()
            .rows();
        let water = sg_rows
            .find(|r| r.has("sku", "SKU005") && r.has("period", "2026-08"))
            .expect("SKU005 2026-08 in SG");
        assert_eq!(water.num("issued_qty"), 300.0, "25 boxes x 12");
        assert_eq!(water.num("closing_qty"), 60.0, "5 boxes x 12");
        assert_eq!(water.num("unit_cost"), 3.0, "36 per box / 12");
        assert_eq!(water.text("category"), "Beverage");

        // Merge with dedup: 19 + 9 - 1 duplicate.
        let canonical = lab.sample_canonical();
        assert_eq!(Rows::load(&canonical).count(), 27);

        // Aggregate: 2 categories x 3 periods, and the groups add back to the total.
        let groups = engine
            .aggregate(&canonical, "category,period")
            .ok()
            .summary();
        assert_eq!(groups.num("groups"), 6.0);
        let issued: f64 = groups
            .list("rows")
            .iter()
            .map(|g| g.num("issued_qty"))
            .sum();
        assert_close(issued, 4072.0, 1e-9, "aggregate groups sum to total issued");

        // Decompose: n_sku x avg_qty x avg_value_per_unit rebuilds the total.
        let tree = engine.decompose(&canonical).ok().analysis();
        let rebuilt = tree.fact("decomp.n_sku")
            * tree.fact("decomp.avg_qty_per_sku")
            * tree.fact("decomp.avg_value_per_unit");
        assert_close(
            rebuilt,
            tree.fact("decomp.total_inventory_value"),
            0.01,
            "identity",
        );

        // Pareto: cumulative share ends at exactly 100%.
        let pareto = engine.pareto(&canonical).ok().analysis();
        let ranking = pareto.detail().list("ranking");
        let last = ranking.last().expect("a non-empty ranking");
        assert_close(last.num("cumulative_pct"), 100.0, 1e-6, "pareto end");

        // Facts: every golden number reproduced.
        let manifest = engine
            .facts_with_plan(&canonical, &Project::plan())
            .ok()
            .manifest();
        for (id, want) in GOLDEN {
            assert_close(manifest.value(id), *want, 1e-6, id);
        }
    }

    #[test]
    fn every_fact_carries_provenance() {
        let lab = Lab::new("provenance");
        let manifest = Manifest::load(&lab.sample_facts());
        let entries = manifest.entries();
        assert_eq!(manifest.declared_count(), entries.len());
        assert!(
            entries.len() >= 20,
            "expected a full manifest, got {}",
            entries.len()
        );
        for (id, fact) in entries {
            let provenance = fact.get("provenance");
            assert!(!provenance.text("step").is_empty(), "{id}: no step");
            assert!(!provenance.text("formula").is_empty(), "{id}: no formula");
            assert_eq!(
                provenance.num("source_rows"),
                27.0,
                "{id}: wrong source row count"
            );
        }
    }

    #[test]
    fn what_if_parameters_move_the_forecast_as_specified() {
        let lab = Lab::new("whatif");
        let canonical = lab.sample_canonical();
        let forecast = |s: Scenario| lab.engine().forecast(&canonical, &s).ok().analysis();
        let base = forecast(Scenario::base());
        let grow = forecast(Scenario::base().growth_pct(10.0));
        let lead = forecast(Scenario::base().lead_time_days(14));
        let safe = forecast(Scenario::base().safety_stock(50));

        let total = |a: &Analysis| a.fact("forecast.total_next_issued");
        assert_close(total(&grow), total(&base) * 1.1, 1e-4, "+10% demand");

        // Doubling lead time doubles every reorder point (safety stock is 0).
        let (base_skus, lead_skus) = (base.detail().list("skus"), lead.detail().list("skus"));
        assert_eq!(base_skus.len(), lead_skus.len());
        for (b, l) in base_skus.iter().zip(&lead_skus) {
            assert_close(
                l.num("reorder_point"),
                2.0 * b.num("reorder_point"),
                1e-5,
                "reorder point at 14 days",
            );
        }

        let risk = |a: &Analysis| a.fact("forecast.stockout_risk_sku_count");
        assert!(
            risk(&safe) >= risk(&base),
            "more safety stock never lowers risk"
        );
    }

    #[test]
    fn shipped_templates_cite_only_real_facts() {
        let lab = Lab::new("templates");
        let facts = lab.sample_facts();
        // monthly-review.md trips its own gate: see known_gaps.
        for name in ["dead-stock.md", "stockout-risk.md", "reorder-whatif.md"] {
            let run = lab.engine().verify(&facts, &Project::template(name));
            assert_eq!(run.code(), 0, "{name} failed verify:\n{}", run.stdout());
            assert!(run.verdict().cited_count() > 0.0, "{name} cites nothing");
        }
    }

    #[test]
    fn gate_blocks_an_invented_fact() {
        let lab = Lab::new("gate");
        let facts = lab.sample_facts();
        let draft = lab.write(
            "draft.md",
            "Stock value {{kpi.total_inventory_value}}; growth {{kpi.fabricated_growth}}.\n",
        );

        let run = lab.engine().verify(&facts, &draft);
        assert_eq!(run.code(), 2, "an invented fact must fail the gate");
        let verdict = run.verdict();
        assert!(!verdict.passed());
        assert_eq!(verdict.unknown_citations(), ["kpi.fabricated_growth"]);

        // Render still fills the real figure, but leaves the fake visible and warns.
        let rendered = lab.engine().render(&facts, &draft).ok();
        assert!(
            rendered.stdout().contains("Stock value 10098;"),
            "{}",
            rendered.stdout()
        );
        assert!(rendered.stdout().contains("{{kpi.fabricated_growth}}"));
        assert!(rendered.stderr().contains("kpi.fabricated_growth"));
    }

    #[test]
    fn clean_report_verifies_and_renders_with_real_values() {
        let lab = Lab::new("clean");
        let facts = lab.sample_facts();
        let draft = lab.write(
            "draft.md",
            "Inventory value {{kpi.total_inventory_value}} across {{kpi.sku_count}} SKUs.\n\
             Issued {{kpi.total_issued_qty}} units, {{variance.total_delta}} above plan \
             ({{variance.total_delta_pct}}%). Dead stock: {{kpi.dead_stock_sku_count}} SKU.\n\
             Turnover {{kpi.overall_turnover}}x; next period {{forecast.total_next_issued}} units.\n",
        );

        let verdict = lab.engine().verify(&facts, &draft).ok().verdict();
        assert!(verdict.passed());
        assert_eq!(verdict.distinct_known(), 8.0);

        let rendered = lab.engine().render(&facts, &draft).ok();
        let text = rendered.stdout();
        assert!(!text.contains("{{"), "unrendered token left:\n{text}");
        for want in [
            "10098",
            "6 SKUs",
            "4072",
            "122 above plan",
            "Dead stock: 1 SKU",
        ] {
            assert!(text.contains(want), "missing `{want}` in:\n{text}");
        }
        assert!(
            rendered.stderr().is_empty(),
            "unexpected warnings: {}",
            rendered.stderr()
        );
    }

    #[test]
    fn facts_are_byte_identical_across_full_reruns() {
        let first = Lab::new("repro-a");
        let second = Lab::new("repro-b");
        let a = std::fs::read(first.sample_facts()).unwrap();
        let b = std::fs::read(second.sample_facts()).unwrap();
        assert!(!a.is_empty());
        assert_eq!(a, b, "two runs from raw sources must give identical bytes");
    }

    #[test]
    fn scale_run_matches_independent_totals() {
        let data = ScaleDataset::from_env();
        let lab = Lab::new("scale");
        let source = lab.source("big.csv", data.source());

        let started = Instant::now();
        let normalized = lab.keep(
            "norm.json",
            lab.engine().normalize(&source, &Project::hn_map()),
        );
        let canonical = lab.keep("canon.json", lab.engine().merge_dedup(&[&normalized]));
        let manifest = lab.engine().facts(&canonical).ok().manifest();
        let elapsed = started.elapsed();
        println!(
            "scale: {} SKUs, {} rows, normalize+merge+facts in {:.2?}",
            data.skus(),
            data.rows(),
            elapsed
        );

        assert_eq!(
            Rows::load(&canonical).count(),
            data.rows(),
            "no row lost or invented"
        );
        let checks = [
            ("kpi.total_issued_qty", data.issued_qty(), 1e-6),
            ("kpi.total_inventory_value", data.inventory_value(), 0.01),
            ("kpi.total_cogs", data.cogs(), 0.01),
            ("kpi.sku_count", data.skus() as f64, 0.0),
            ("kpi.period_count", 12.0, 0.0),
            ("kpi.dead_stock_sku_count", data.dead_stock_skus(), 0.0),
        ];
        for (id, want, tolerance) in checks {
            assert_close(manifest.value(id), want, tolerance, id);
        }

        let rebuilt = manifest.value("decomp.n_sku")
            * manifest.value("decomp.avg_qty_per_sku")
            * manifest.value("decomp.avg_value_per_unit");
        let total = manifest.value("decomp.total_inventory_value");
        assert_close(
            rebuilt,
            total,
            total * 1e-6 + 0.01,
            "decomposition identity at scale",
        );
        assert!(elapsed.as_secs() < 60, "pipeline took {elapsed:?}");
    }

    #[test]
    fn messy_data_is_flagged_by_profile_without_crashing() {
        let lab = Lab::new("messy");
        let source = lab.source("messy.csv", &HnSource::messy());

        let profile = lab.engine().profile(&source).ok().profile();
        assert!(
            profile.column("qty_out").flag("mixed_type"),
            "'12 pcs' in qty_out"
        );
        assert_eq!(
            profile
                .column("qty_close")
                .get("numeric_summary")
                .num("negative_count"),
            1.0
        );
        assert_eq!(profile.column("sku").num("null_count"), 1.0, "blank SKU");
        assert_eq!(profile.column("qty_in").num("null_count"), 1.0, "short row");

        // Non-ASCII names with embedded commas survive the round trip.
        let rows = lab
            .engine()
            .normalize(&source, &Project::hn_map())
            .ok()
            .rows();
        assert!(rows.find(|r| r.has("sku_name", "Bánh quy, bơ")).is_some());
    }

    #[test]
    fn bad_inputs_fail_with_clear_errors_not_crashes() {
        let lab = Lab::new("bad");
        let engine = lab.engine();
        let broken = lab.write("broken.json", "{\"broken\": ");
        let parquet = lab.write("data.parquet", "x");
        let bad_map = lab.write("bad_map.json", "{ not json");
        let empty = lab.write("empty.json", "[]");
        let canonical = lab.sample_canonical();
        let csv = Project::hn_source();

        let mut cases = vec![
            (
                "missing file",
                engine.profile(&lab.file("nope.csv")),
                "reading",
            ),
            ("broken JSON", engine.profile(&broken), "parsing json"),
            (
                "unsupported format",
                engine.profile(&parquet),
                "unsupported source format",
            ),
            (
                "missing column",
                engine.aggregate(&canonical, "region"),
                "required column `region`",
            ),
            (
                "broken mapping",
                engine.normalize(&csv, &bad_map),
                "parsing normalize map",
            ),
            (
                "missing manifest",
                engine.verify(&lab.file("no.json"), &csv),
                "reading",
            ),
            ("empty dataset", engine.facts(&empty), "required column"),
        ];
        if !cfg!(feature = "xlsx") {
            cases.push((
                "xlsx without feature",
                engine.profile(&lab.file("x.xlsx")),
                "--features xlsx",
            ));
        }
        for (case, run, needle) in cases {
            run.expect_clean_error(case, needle);
        }
    }

    #[test]
    fn gui_server_runs_the_same_pipeline_as_the_cli() {
        let lab = Lab::new("serve");
        let server = Server::start();

        let (status, page) = server.page();
        assert_eq!(status, 200);
        assert!(page.contains("<html"), "not the GUI page:\n{page}");

        let run = server.run();
        assert_eq!(run.get("merge").num("rows_out"), 27.0);
        assert_eq!(run.get("merge").num("removed"), 1.0);
        assert_eq!(run.get("facts").num("count"), 24.0);
        assert_eq!(
            server.facts(),
            Manifest::load(&lab.sample_facts()),
            "the GUI's facts must equal the CLI's, fact for fact"
        );

        assert_eq!(
            server.status_for_host("evil.example"),
            403,
            "a foreign Host must be refused"
        );
    }
}

// ======================================================================= known gaps

mod known_gaps {
    use super::kit::*;

    /// Desired: a quantity that is not a number stops the pipeline (or is
    /// reported as a fact), instead of being summed as 0.
    #[test]
    fn text_in_a_quantity_column_is_counted_as_zero() {
        let lab = Lab::new("gap-text");
        let canonical = lab.canonical(
            "text",
            &HnSource::with_rows(&[
                "2026-08,SKU201,Green Tea,Beverage,HN,100,50,10,140,pcs,4",
                "2026-08,SKU202,Seaweed,Snack,HN,20,30,12 pcs,38,pcs,7",
            ]),
        );
        let manifest = lab.engine().facts(&canonical).ok().manifest();
        // SKU202 sold 12, but "12 pcs" is read as 0: the 12 units vanish and
        // SKU202 is reported as dead stock.
        assert_eq!(manifest.value("kpi.total_issued_qty"), 10.0);
        assert_eq!(manifest.value("kpi.dead_stock_sku_count"), 1.0);
    }

    /// Desired: a unit missing from the mapping's unit_map is an error.
    #[test]
    fn unknown_unit_is_treated_as_pieces() {
        let lab = Lab::new("gap-unit");
        let source = lab.source(
            "unit.csv",
            &HnSource::with_rows(&["2026-08,SKU106,Soda Crate,Beverage,HN,2,1,1,2,case,48"]),
        );
        let run = lab.engine().normalize(&source, &Project::hn_map()).ok();
        let rows = run.rows();
        assert_eq!(
            rows.row(0).num("issued_qty"),
            1.0,
            "1 case kept as 1 piece, no conversion"
        );
        assert_eq!(
            rows.row(0).num("unit_cost"),
            48.0,
            "cost per case kept as cost per piece"
        );
        assert!(run.stderr().is_empty(), "and no warning is printed");
    }

    /// Desired: periods that are not a real YYYY-MM month are rejected.
    #[test]
    fn impossible_and_unparsed_periods_pass_normalize() {
        let lab = Lab::new("gap-period");
        let canonical = lab.canonical(
            "period",
            &HnSource::with_rows(&[
                "2026-08,SKU301,Tea,Beverage,HN,1,1,1,1,pcs,1",
                "2026-13,SKU302,Dumplings,Frozen,HN,1,1,1,1,pcs,1",
                "Aug 2026,SKU303,Biscuits,Snack,HN,1,1,1,1,pcs,1",
            ]),
        );
        let rows = Rows::load(&canonical);
        assert_eq!(rows.row(1).text("period"), "2026-13");
        assert_eq!(rows.row(2).text("period"), "Aug 2026");
        let manifest = lab.engine().facts(&canonical).ok().manifest();
        assert_eq!(
            manifest.value("kpi.period_count"),
            3.0,
            "one real month counted as three"
        );
    }

    /// Desired: negative stock, and opening + received - issued != closing, are
    /// caught before any fact is computed.
    #[test]
    fn impossible_stock_figures_flow_into_facts() {
        let lab = Lab::new("gap-stock");
        let canonical = lab.canonical(
            "stock",
            &HnSource::with_rows(&[
                "2026-08,SKU401,Iced Coffee,Beverage,HN,10,0,30,-20,pcs,9",
                "2026-08,SKU402,Juice Pack,Beverage,HN,50,50,50,999,pcs,5",
            ]),
        );
        let manifest = lab.engine().facts(&canonical).ok().manifest();
        // -20 x 9 + 999 x 5. The balance says SKU402 should close at 50, not 999.
        assert_eq!(manifest.value("kpi.total_inventory_value"), 4815.0);
    }

    /// Desired: a row without a SKU is rejected, not counted as a product.
    #[test]
    fn blank_sku_is_counted_as_a_product() {
        let lab = Lab::new("gap-sku");
        let canonical = lab.canonical(
            "sku",
            &HnSource::with_rows(&[
                "2026-08,SKU501,Tea,Beverage,HN,1,1,1,1,pcs,1",
                "2026-08,,Mystery Item,Snack,HN,1,1,1,1,pcs,1",
            ]),
        );
        let manifest = lab.engine().facts(&canonical).ok().manifest();
        assert_eq!(manifest.value("kpi.sku_count"), 2.0);
    }

    /// Desired: verify flags numbers typed into prose, not only unknown {{ids}}.
    #[test]
    fn literal_numbers_in_a_report_bypass_verify() {
        let lab = Lab::new("gap-literal");
        let facts = lab.sample_facts();
        let draft = lab.write(
            "draft.md",
            "Inventory value was {{kpi.total_inventory_value}}, up 37% on last quarter.\n",
        );
        let run = lab.engine().verify(&facts, &draft);
        assert_eq!(run.code(), 0, "the invented 37% passes the gate");
        assert!(run.verdict().passed());
    }

    /// Desired: the shipped monthly template passes verify once its facts exist.
    #[test]
    fn monthly_review_template_fails_its_own_gate() {
        let lab = Lab::new("gap-template");
        let run = lab
            .engine()
            .verify(&lab.sample_facts(), &Project::template("monthly-review.md"));
        // The guidance note quotes the token syntax itself: `{{...}}` and `{{fact.id}}`.
        assert_eq!(run.code(), 2);
        assert_eq!(run.verdict().unknown_citations(), ["...", "fact.id"]);
    }

    /// Desired: an unknown --method / --measure is an error, not a silent default.
    #[test]
    fn unknown_option_values_fall_back_silently() {
        let lab = Lab::new("gap-options");
        let canonical = lab.sample_canonical();
        let engine = lab.engine();

        let holt = engine
            .forecast(&canonical, &Scenario::base())
            .ok()
            .analysis();
        let typo = engine
            .forecast(&canonical, &Scenario::base().method("prophet"))
            .ok()
            .analysis();
        assert_eq!(
            typo.fact("forecast.total_next_issued"),
            holt.fact("forecast.total_next_issued"),
            "Holt was computed"
        );
        assert_eq!(
            typo.detail().text("method"),
            "prophet",
            "but labelled as the typo"
        );

        let by_qty = engine.pareto(&canonical).ok().analysis();
        let by_revenue = engine.pareto_by(&canonical, "revenue").ok().analysis();
        assert_eq!(
            by_qty.detail().get("ranking"),
            by_revenue.detail().get("ranking")
        );
        assert_eq!(by_revenue.detail().text("measure"), "revenue");
    }

    /// Desired: a SKU's stock position is the sum over warehouses for the latest
    /// period, whatever order the sources were merged in.
    #[test]
    fn forecast_stock_position_depends_on_input_order() {
        let lab = Lab::new("gap-order");
        // One SKU in two warehouses; together they close at 505 and sell 100 a month.
        let a = lab.canonical(
            "wh_a",
            &HnSource::with_rows(&[
                "2026-01,SKU601,Rice,Snack,A,105,0,50,55,pcs,2",
                "2026-02,SKU601,Rice,Snack,A,55,0,50,5,pcs,2",
                "2026-03,SKU601,Rice,Snack,A,5,50,50,5,pcs,2",
            ]),
        );
        let b = lab.canonical(
            "wh_b",
            &HnSource::with_rows(&[
                "2026-01,SKU601,Rice,Snack,B,500,50,50,500,pcs,2",
                "2026-02,SKU601,Rice,Snack,B,500,50,50,500,pcs,2",
                "2026-03,SKU601,Rice,Snack,B,500,50,50,500,pcs,2",
            ]),
        );
        let ab = lab.keep("ab.json", lab.engine().merge(&[&a, &b]));
        let ba = lab.keep("ba.json", lab.engine().merge(&[&b, &a]));
        let forecast = |data: &std::path::Path| {
            lab.engine()
                .forecast(data, &Scenario::base())
                .ok()
                .analysis()
        };
        let (fab, fba) = (forecast(&ab), forecast(&ba));

        // Only one warehouse's closing stock is used: 500 in one order, 5 in the other.
        assert_eq!(fab.detail().list("skus")[0].num("last_closing"), 500.0);
        assert_eq!(fba.detail().list("skus")[0].num("last_closing"), 5.0);
        assert_eq!(fab.fact("forecast.stockout_risk_sku_count"), 0.0);
        assert_eq!(fba.fact("forecast.stockout_risk_sku_count"), 1.0);
    }
}
