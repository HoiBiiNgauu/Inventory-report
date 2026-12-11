# Reorder What-If Report — <PERIOD_LABEL>

Compare scenarios by running `invrep forecast` with different parameters and (for
each) `invrep facts` into a separate manifest, e.g.:

- Base:   `invrep forecast canonical.json`
- +10% demand: `--growth-pct 10`
- Longer lead time: `--lead-time-days 14`
- Higher safety stock: `--safety-stock 50`

## Executive summary
State, per scenario, next-period demand and SKUs at stockout risk. (Cite each
scenario's own manifest, e.g. `{{forecast.total_next_issued}}` and
`{{forecast.stockout_risk_sku_count}}` from that run.)

## Scenario comparison
| Scenario | growth % | lead time (d) | safety stock | Forecast demand | SKUs at risk |
|----------|----------|---------------|--------------|-----------------|--------------|
| Base     | 0        | 7             | 0            |                 |              |
| +10% dmd | 10       | 7             | 0            |                 |              |
| Lead 14d | 0        | 14            | 0            |                 |              |

## Interpretation
Which lever moves stockout risk most? Where is the policy most sensitive?

## Recommendation
Chosen reorder policy (reorder point, order qty, review cadence) and why, given the
scenarios.

## Assumptions
Each scenario's parameters are the assumptions; the reader can re-run with their own.
Forecast method and horizon from the manifest.
