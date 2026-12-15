#!/usr/bin/env bash
# Compares the cold and incremental build times of the default features at HEAD with those at BASE,
# on the same machine, and fails on a regression over 10% (engineering.md, build-time budget). A
# difference under one second is runner noise, not a regression: incremental builds take about that.
#
# Usage: ci/build-time.sh <base-rev>
set -euo pipefail
base="$1"
runs=3

# Median of the wall-clock seconds of `runs` executions of "$@".
measure() {
  local times=()
  for _ in $(seq "$runs"); do
    "$PREPARE"
    local start end
    start=$(date +%s.%N)
    "$@" >/dev/null 2>&1
    end=$(date +%s.%N)
    times+=("$(echo "$end - $start" | bc)")
  done
  printf '%s\n' "${times[@]}" | sort -n | sed -n "$(( (runs + 1) / 2 ))p"
}

cold_prepare() { cargo clean -p agent -p agent-macros --target-dir "$TARGET" >/dev/null 2>&1 || true; }
incremental_prepare() { touch agent/src/lib.rs; }

# Times the default-feature build of the tree in the current directory into its own target dir,
# outside every checkout so nothing it writes can end up in a commit.
times_of() {
  TARGET="$workdir/target-$2"
  export TARGET
  cargo build -p agent --target-dir "$TARGET" >/dev/null 2>&1   # dependencies, once
  PREPARE=cold_prepare
  local cold incremental
  cold=$(measure cargo build -p agent --target-dir "$TARGET")
  PREPARE=incremental_prepare
  incremental=$(measure cargo build -p agent --target-dir "$TARGET")
  echo "$cold $incremental"
}

workdir="$(mktemp -d)"
trap 'git worktree remove --force "$workdir/base" 2>/dev/null || true; rm -rf "$workdir"' EXIT
git worktree add --quiet "$workdir/base" "$base"
read -r head_cold head_inc < <(times_of "$PWD" head)
read -r base_cold base_inc < <(cd "$workdir/base" && times_of "$workdir/base" base)

report() {
  local name="$1" before="$2" after="$3"
  local change
  change=$(echo "scale=1; ($after - $before) * 100 / $before" | bc)
  echo "| $name | ${before}s | ${after}s | ${change}% |"
  if (( $(echo "$after > $before * 1.10 && $after - $before > 1" | bc) )); then
    echo "::error::$name build of default features regressed by ${change}% (budget: 10%)" >&2
    touch "$workdir/regressed"
  fi
}
summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
{
  echo "| build (default features) | base | head | change |"
  echo "| --- | --- | --- | --- |"
  report cold "$base_cold" "$head_cold"
  report incremental "$base_inc" "$head_inc"
} | tee -a "$summary"
if [[ -e "$workdir/regressed" ]]; then exit 1; fi
