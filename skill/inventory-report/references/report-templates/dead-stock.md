# Dead & Slow-Moving Stock Report — <PERIOD_LABEL>

Source facts: `invrep facts` (dead-stock count) + `invrep pareto canonical.json
--by sku --measure inventory_value` (where the tied-up value sits) + the `kpis`
detail block (`dead_stock_skus` list).

## Executive summary
- **{{kpi.dead_stock_sku_count}}** SKU(s) had zero issues across the period
  (dead stock), out of {{kpi.sku_count}}.
- Total inventory value is **{{kpi.total_inventory_value}}**; identify how much is
  frozen in dead/slow movers (from the pareto-by-value detail).

## Dead stock (zero movement)
List the `dead_stock_skus` from the `kpis` detail: SKU, name, closing qty, value,
how many periods idle.

## Slow movers (low turnover)
From `aggregate --by sku`, list SKUs with turnover well below
{{kpi.overall_turnover}}× or days-of-supply far above
{{kpi.overall_days_of_supply}}.

## Recommendations
- Clearance / markdown candidates (value freed).
- Return-to-supplier or write-off where appropriate.
- Reorder-policy change to stop re-accumulation.

## Assumptions & notes
Definition of "dead" (zero issues in the window) and "slow" (turnover threshold),
plus any data-quality caveats from `invrep profile`.
