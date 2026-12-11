# Monthly Inventory Review — <PERIOD_LABEL>

> `{{...}}` is reserved for engine facts only. Use `<...>` for human fill-ins like
> `<PERIOD_LABEL>`. Every number must be a `{{fact.id}}` token from `facts.json`.
> Run `invrep verify` before finalizing,
> then `invrep render` to produce the delivered copy.

## 1. Executive summary (for the manager, 30 seconds)
- Inventory value at period end: **{{kpi.total_inventory_value}}** across
  **{{kpi.sku_count}}** SKUs and {{kpi.period_count}} periods.
- Throughput: **{{kpi.total_issued_qty}}** units issued (COGS {{kpi.total_cogs}}).
- Inventory turnover **{{kpi.overall_turnover}}×**, days of supply
  **{{kpi.overall_days_of_supply}}**.
- Demand vs plan: actual {{variance.total_actual}} vs plan {{variance.total_plan}}
  (**{{variance.total_delta_pct}}%**, delta {{variance.total_delta}}).
- **{{kpi.dead_stock_sku_count}}** dead-stock SKU(s) and
  **{{forecast.stockout_risk_sku_count}}** SKU(s) at stockout risk next period.

## 2. Descriptive — what happened
Summarize the `aggregate` output by category and period. State the mix: the top
item alone is **{{pareto.top1_share_pct}}%** of issued volume; the vital few
(**{{pareto.vital_few_count}}** SKUs) cover **{{pareto.vital_few_share_pct}}%**.

Inventory value decomposes exactly as
`n_sku × avg_qty_per_sku × avg_value_per_unit` =
{{decomp.n_sku}} × {{decomp.avg_qty_per_sku}} × {{decomp.avg_value_per_unit}} =
**{{decomp.total_inventory_value}}**.

## 3. Diagnostic — why (variance + 5 Why)
For each material variance vs plan (from `variance` detail), apply 5 Why:
- Observation → Why1 → Why2 → … → root cause.
- Drill down with `pareto`/`aggregate` by SKU, category, warehouse.

## 4. Predictive — what's next
Next-period forecast (method & horizon from the manifest): total issued
**{{forecast.total_next_issued}}** over horizon {{forecast.horizon}} period(s).
SKUs at stockout risk: **{{forecast.stockout_risk_sku_count}}**. Include any
what-if scenario you ran (growth %, lead time, safety stock).

## 5. Recommendations
Specific, each with an owner and a target period:
- Reorder: … (SKUs at stockout risk)
- Clear/returns: … (dead stock)
- Rebalance: … (warehouse imbalance)

## 6. Assumptions & data-quality notes
- Forecast method/horizon and the assumptions behind it (past demand predicts
  future; lead times hold; no structural change).
- Data-quality issues from `invrep profile` (duplicates, nulls, mixed types,
  outliers) and how they were handled.
