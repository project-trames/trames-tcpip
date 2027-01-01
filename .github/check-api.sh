#!/bin/sh
# Compare against the last public API, including across pre-1.0 minor
# versions where Cargo would otherwise allow breaking changes.
set -eu
baseline=v0.20.1
git rev-parse --verify "$baseline^{commit}" >/dev/null
for features in --default-features --all-features; do
    cargo semver-checks --workspace --baseline-rev "$baseline" --release-type minor "$features"
done
