#!/usr/bin/env bash
set -euo pipefail

current_file="$1"
baseline_file="$2"

instruction_count() {
  awk '/^summary:/ { print $2; exit }' "$1"
}

if [[ ! -f "$baseline_file" ]]; then
  mkdir -p "$(dirname "$baseline_file")"
  cp "$current_file" "$baseline_file"
  echo "Seeded Callgrind instruction baseline from $current_file"
  exit 0
fi

current="$(instruction_count "$current_file")"
baseline="$(instruction_count "$baseline_file")"
if [[ -z "$current" || -z "$baseline" ]]; then
  echo "Callgrind output is missing an instruction summary" >&2
  exit 1
fi

limit=$((baseline + baseline / 20))
if (( current > limit )); then
  change=$((10000 * (current - baseline) / baseline))
  printf 'Instruction regression: %d -> %d (%d.%02d%%; limit 5.00%%)\n' \
    "$baseline" "$current" "$((change / 100))" "$((change % 100))" >&2
  exit 1
fi

printf 'Instruction count accepted: %d -> %d (limit %d)\n' \
  "$baseline" "$current" "$limit"

# Tighten a persistent reference baseline only after an improvement larger than
# the allowed noise/regression window.
improvement_limit=$((baseline - baseline / 20))
if (( current < improvement_limit )); then
  cp "$current_file" "$baseline_file"
  echo "Updated persistent instruction baseline after >5% improvement"
fi
