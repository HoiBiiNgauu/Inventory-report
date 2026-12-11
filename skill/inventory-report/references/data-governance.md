# Data governance & security (Part 1 and Part 4)

The pipeline is designed so the AI agent sees **aggregated facts**, not raw
sensitive rows. Follow `data/config/governance.yaml`. This note explains it.

## 1. Classify before you share
Every column is `public`, `sensitive_cost`, or `pii`:
- **public** — periods, SKU ids/names, categories, warehouses, quantities. Safe to
  show and to send to the model.
- **sensitive_cost** — `unit_cost` and anything derived that reveals absolute
  margins. Internal reports only; external reports get an index vs a baseline.
- **pii** — none in the sample data. Any customer/employee/supplier-contact field
  added later is PII: redact before sharing, never send to the model.

## 2. What the agent receives
Send to the model: the facts manifest (`facts.json`), structure reports, and
quality reports — numbers with provenance. Do **not** paste raw per-transaction
rows carrying cost or PII into the model unless a task specifically requires it,
and then only the minimum rows.

## 3. Access limits
The pipeline reads only directories in `allowed_read_paths`. When you connect a
real folder, mailbox, or business system (Part 4), scope the connector to exactly
the inbox label / folder / query that holds the source files — nothing broader.

## 4. Why this design is "under control"
- The engine is deterministic and local: same input → identical output bytes.
- The model cannot introduce a number: the `verify` gate rejects any figure not in
  the manifest.
- Cost/PII exposure is a conscious classification decision, not an accident of
  pasting a spreadsheet into a chat.

## 5. Handing data to a colleague
When you hand off, hand off the governance file too, and have the recipient
re-classify their own columns — their sources may contain PII yours did not.
