---
name: inventory-report
description: Turn raw inventory / supply-chain data into a verified report. Use when asked to analyze stock, inventory, warehouse, SKU, turnover, days-of-supply, dead stock, reorder, or stockout data, or to produce a monthly inventory review, stockout-risk, dead-stock, or reorder what-if report. Drives the deterministic `invrep` engine for every calculation and never invents numbers.
---

# Inventory Report Skill

This skill produces inventory reports whose every figure is computed by the
`invrep` engine (a deterministic Rust binary), not by the model. Your job is to
orchestrate the engine, verify the numbers, and write the narrative. **You never
do arithmetic yourself and you never state a number the engine did not produce.**

## The contract (why this skill exists)

- The engine emits a **facts manifest** (`facts.json`): every figure has an `id`,
  a value, a unit, and provenance (formula + source rows).
- Your narrative cites figures as `{{fact.id}}` tokens.
- `invrep verify` fails (exit code 2) if you cite an id that is not in the
  manifest. That is the anti-hallucination gate. Run it before you finalize.
- `invrep render` substitutes `{{fact.id}}` with the real value for the final copy.

## Delegating the task (the 4 components)

Before running anything, restate the task in the four components from
`references/task-template.md`: **goal, data, output format, verification**. If any
is unclear, ask. Do not start on a vague brief.

## Governance first (Part 1 & 4)

Read `data/config/governance.yaml`. Only read files under `allowed_read_paths`.
Send the model aggregated facts, structure, and quality reports — **not** raw rows
carrying `unit_cost` or any PII. Cost figures never go in an external report.

## Pipeline (run with Claude Code; the engine binary is `invrep`)

Build once: `cargo build --release` in `engine/` (binary at
`engine/target/release/invrep`). Then, per report:

1. **Inspect** each source — structure and quality:
   - `invrep ingest <source>` → columns + inferred types
   - `invrep profile <source>` → nulls, mixed types, duplicates, outliers
   - Summarize quality issues for the reader; decide whether to proceed or clean.
2. **Normalize** each source to the canonical schema with its map:
   - `invrep normalize <source> --map <map.json> > norm_<x>.json`
3. **Merge** all normalized files (drop exact duplicates):
   - `invrep merge norm_a.json norm_b.json --dedup > canonical.json`
4. **Build the facts manifest** (descriptive + diagnostic + predictive at once):
   - `invrep facts canonical.json --plan <plan.csv> > facts.json`
   - For deeper detail, also run `aggregate`, `decompose`, `pareto`, `variance`,
     `forecast` as needed (each prints facts + a `detail` block).
5. **Scenarios (what-if)**: re-run `forecast` with `--growth-pct`, `--lead-time-days`,
   `--safety-stock` to simulate demand/lead-time/safety-stock changes.
6. **Write** the report from a template in `references/report-templates/`, citing
   every number as `{{fact.id}}`.
7. **Verify**: `invrep verify --facts facts.json --report draft.md`. If it fails,
   fix the citation — never the manifest.
8. **Render**: `invrep render --facts facts.json --report draft.md > final.md`.
9. **Challenge your own conclusions** (Part 3): list the assumptions behind the
   forecast and recommendations (method, horizon, that past demand predicts future,
   that lead times hold). State them in the report's assumptions section.
10. **Export / visualize**: use the `dataviz` skill for charts and the `docx`/`pptx`
    skills to export to Word/PowerPoint/HTML or a company template.

## Report structure (Part 4)

Every report has: **executive summary** (3–5 bullets a manager reads in 30s) →
**analysis** (descriptive → diagnostic → predictive) → **recommendations** (specific,
owner, next period) → **assumptions & data-quality notes**.

## Scripts

`scripts/run_pipeline.ps1` (Windows) and `scripts/run_pipeline.sh` (bash) run steps
1–4 and leave `canonical.json` + `facts.json` in `reports/`. Read them before use.

## Handoff

To hand this to a colleague: give them the `engine/` (or a built `invrep` binary),
the `data/mappings/` for their sources, their `governance.yaml`, and this skill.
They point the maps at their columns and run the same commands.
