#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --workspace
cargo run --locked --example shared
cargo run --locked -p x-review < fixtures/report.json
python3 scripts/transport.py
python3 scripts/smoke.py
