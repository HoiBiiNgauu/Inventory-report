#!/usr/bin/env bash
# Runs the sample pipeline end-to-end (bash / Linux / macOS / Git Bash).
# Adapt the `jobs` list to point at your own sources + maps.
#
# Usage (from the project root):  ./skill/inventory-report/scripts/run_pipeline.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
ENGINE="$ROOT/engine"
EXE="$ENGINE/target/release/invrep"
REPORTS="$ROOT/reports"
mkdir -p "$REPORTS"

if [ ! -x "$EXE" ]; then
    echo "Building engine (release)..."
    (cd "$ENGINE" && cargo build --release)
fi

# "source|map|output"
jobs=(
    "data/samples/source_hn.csv|data/mappings/map_hn.json|hn.json"
    "data/samples/source_sg.json|data/mappings/map_sg.json|sg.json"
)
norm_files=()
for j in "${jobs[@]}"; do
    IFS='|' read -r src map out <<< "$j"
    echo "normalize $src"
    "$EXE" normalize "$ROOT/$src" --map "$ROOT/$map" > "$REPORTS/$out"
    norm_files+=("$REPORTS/$out")
done

echo "merge (dedup)"
"$EXE" merge "${norm_files[@]}" --dedup > "$REPORTS/canonical.json"

echo "facts (+plan)"
"$EXE" facts "$REPORTS/canonical.json" --plan "$ROOT/data/config/plan.csv" > "$REPORTS/facts.json"

echo "Done. canonical.json and facts.json are in $REPORTS"
