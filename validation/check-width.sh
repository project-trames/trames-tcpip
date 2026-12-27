#!/usr/bin/env bash
# Run from the workspace root with wasm32-wasip1 installed and Node.js 20+.
set -euo pipefail
results=$(mktemp -d)
trap 'rm -rf "$results"' EXIT
export CARGO_TARGET_WASM32_WASIP1_RUNNER="node --no-warnings $PWD/validation/wasi-run.cjs"

# Preview 1 is single-threaded here, and a panic aborts instead of unwinding.
# Both excluded integration tests are exercised by the native test job.
cargo test --workspace --locked --all-features --target wasm32-wasip1 --lib --tests -- \
  --test-threads=1 \
  --skip offload::independent_owners_process_distinct_peers_on_the_same_port \
  --skip direct_send_commits_only_the_bytes_returned_by_the_callback

measure() {
  local name=$1
  shift
  cargo test --release --locked --all-features --test streams "$@" \
    competing_congestion_controllers -- --ignored --nocapture --test-threads=1 \
    | tee "$results/$name.log"
  # libtest can prefix the first line with the test name.
  grep -Eo '[0-9]+Mbps .* drops=[0-9]+,[0-9]+' "$results/$name.log" > "$results/$name"
  test "$(wc -l < "$results/$name")" -eq 12
}

measure native
measure wasm32 --target wasm32-wasip1
diff -u "$results/native" "$results/wasm32"
