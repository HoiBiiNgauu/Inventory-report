# inventory-report — raw data → verified inventory report

A capstone that runs the whole course pipeline (`idea.md`) for the
**inventory / supply-chain** domain: from raw multi-source data to a finished,
number-verified report, packaged as a reusable Claude Skill.

**The control principle:** a deterministic **Rust engine** (`invrep`) does every
calculation and emits a **facts manifest** where each figure carries its formula
and source rows. **Claude** orchestrates, verifies, and writes the narrative — and
is *mechanically prevented* from stating a number the engine did not produce. That
is how you get "near perfect, under the control of a data engineer."

> Nguyên tắc kiểm soát: động cơ Rust tính mọi con số (xác định, tái lập được); AI
> chỉ điều phối và viết diễn giải, không được tự bịa số — cổng `verify` sẽ chặn.

---

## Quick start (Windows PowerShell)

```powershell
# 1. Build the engine (uses the self-contained GNU toolchain; no Visual Studio needed)
cd engine
cargo build --release
cargo test            # 8 tests: golden numbers, reproducibility, verify gate

# 2. Run the whole pipeline on the sample data
cd ..
.\skill\inventory-report\scripts\run_pipeline.ps1
#   -> reports\canonical.json and reports\facts.json

# 3. Write a report citing {{fact.id}} tokens, then gate + render it
engine\target\release\invrep verify  --facts reports\facts.json --report reports\draft_monthly.md
engine\target\release\invrep render  --facts reports\facts.json --report reports\draft_monthly.md > reports\final_monthly.md
```

On bash/macOS/Linux use `skill/inventory-report/scripts/run_pipeline.sh`.

---

## The engine commands (one per pipeline step)

| Command | What it does | Course part |
|---|---|---|
| `invrep ingest <src>` | Load CSV/JSON (xlsx via `--features xlsx`); report structure | 2 |
| `invrep profile <src>` | Quality: nulls, mixed types, duplicates, outliers | 2 / 1 |
| `invrep normalize <src> --map <m>` | Map a source to the canonical schema (units, dates, categories) | 2 |
| `invrep merge a.json b.json --dedup` | Union multi-source/period into one table | 2 |
| `invrep aggregate <c> --by category,period` | Sum + derived metrics by dimensions | 2 |
| `invrep decompose <c>` | Exact value decomposition (n × avg qty × avg value) | 3 |
| `invrep pareto <c> --by sku` | 80/20 ranking | 3 |
| `invrep variance <c> --plan plan.csv` | Actual vs plan, with delta % | 3 |
| `invrep forecast <c> --growth-pct 10 ...` | Next-period forecast + reorder/stockout what-if | 3 |
| `invrep facts <c> --plan plan.csv` | Consolidated facts manifest (source of truth) | 1 / 4 |
| `invrep verify --facts f.json --report r.md` | Fail (exit 2) if a report cites a non-existent figure | 1 |
| `invrep render --facts f.json --report r.md` | Substitute `{{fact.id}}` with real values | 4 |

---

## How it covers the 4 course parts

1. **AI Agent basics & governance** — the 4-component task template
   (`skill/.../references/task-template.md`), data classification
   (`data/config/governance.yaml`), and the hallucination gate (`verify`).
2. **Descriptive** — `ingest`, `profile`, `normalize`, `merge`, `aggregate`.
3. **Diagnostic & predictive** — `variance` (+ 5-Why in the template),
   `decompose`, `pareto`, `forecast` with what-if scenarios.
4. **Reporting automation & Skill** — the `inventory-report` Skill, report
   templates (monthly / stockout / dead-stock / reorder what-if), and the
   verify→render→export flow. Connectors (folder/mailbox) replace `data/samples/`
   in production; scope them via `governance.yaml`.

---

## Layout

```
engine/      Rust engine (invrep) + tests
skill/inventory-report/   the Claude Skill (SKILL.md, references, templates, scripts)
data/samples/   synthetic multi-source, multi-period inventory data (with defects)
data/mappings/  per-source column/unit/category maps
data/config/    plan.csv (targets) + governance.yaml (security policy)
reports/        generated artifacts (gitignored)
```

## Going to production
Point the mapping files at your real columns, drop your periodic exports into a
connector-scoped folder (or mailbox), and run the same commands. The engine and the
verify gate are unchanged — only the source paths and `governance.yaml` differ.

## Build notes
- Default build is pure-Rust (CSV + JSON) and links with the self-contained
  `stable-x86_64-pc-windows-gnu` toolchain — no Visual Studio / MinGW required.
- `.xlsx` ingestion is optional: `cargo build --features xlsx` (needs a full
  toolchain with `dlltool`/`link.exe`).
