# Stockout-Risk Report — <PERIOD_LABEL>

Source facts: run `invrep forecast canonical.json --lead-time-days <L>
--safety-stock <S>` and `invrep facts ... > facts.json`.

## Executive summary
- **{{forecast.stockout_risk_sku_count}}** SKU(s) are projected below safety stock
  next period (horizon {{forecast.horizon}}), out of {{kpi.sku_count}} SKUs.
- Forecast total demand next period: **{{forecast.total_next_issued}}** units.

## At-risk SKUs
From the `forecast` detail block, list each SKU where `stockout_risk = true`, with:
projected closing, reorder point, and recommended reorder quantity.

| SKU | Forecast demand | Last closing | Projected closing | Reorder point | Action |
|-----|-----------------|--------------|-------------------|---------------|--------|

## Why these are at risk (diagnostic)
Tie each to demand trend (forecast history), lead time, and recent variance.

## Recommendations
- Immediate reorders (SKU, qty, supplier, by when).
- Safety-stock adjustments where demand variance is high.

## Assumptions
Lead time = …, safety stock = …, days in period = 30, method = …. These drive the
reorder points; state them so the reader can challenge them.
