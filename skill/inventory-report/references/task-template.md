# Task delegation template (the 4 components)

Chatbots answer; agents complete delegated tasks. Delegate every report run with
these four components filled in. If you cannot fill one, ask before starting.

## 1. Goal (Mục tiêu)
What decision does this report support, and who reads it?
- Example: "Monthly inventory review for the ops manager, to decide reorder
  priorities and flag dead stock for clearance."

## 2. Data (Dữ liệu)
Which sources, which periods, which columns — and their sensitivity class.
- Sources + formats (e.g. `source_hn.csv`, `source_sg.json`)
- Period range (e.g. 2026-08 .. 2026-10)
- Mapping files per source (`map_hn.json`, `map_sg.json`)
- Plan/target file for variance (`plan.csv`)
- Sensitivity: which columns are cost/PII (see governance.yaml)

## 3. Output format (Định dạng kết quả)
- Report type/template (monthly-review, stockout-risk, dead-stock, reorder-whatif)
- Delivery format (Markdown, Word, PowerPoint, HTML, company template)
- Audience level (internal with cost, or external without)
- Required sections and length

## 4. Verification (Cách kiểm chứng)
How we confirm the numbers are real before anyone acts on them.
- Every figure cited as `{{fact.id}}` from `facts.json`
- `invrep verify` passes (no unknown citations)
- Spot-check 2–3 headline figures by hand or against the source system
- Data-quality issues from `invrep profile` disclosed in the report

---

## Hallucination warning signs (reject the draft if you see these)
- A number in the prose that is **not** a `{{fact.id}}` token.
- A figure that `verify` cannot find in the manifest.
- A trend or cause asserted without a drill-down/variance fact behind it.
- A forecast stated without its method, horizon, and assumptions.
- Totals that do not reconcile (parts should sum to the whole; check `decompose`).
