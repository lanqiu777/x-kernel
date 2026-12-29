#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
cargo test --locked --workspace
cargo build --locked --workspace
target/debug/x-app check profiles/team.json
cargo run --locked --example shared
cargo run --locked --example live
cargo run --locked -p x-review < fixtures/report.json
python3 scripts/transport.py
python3 scripts/smoke.py
python3 scripts/recovery.py
python3 sdk/python/check.py
python3 scripts/team.py
python3 scripts/studio.py
python3 scripts/studio_teams.py
python3 scripts/providers.py
python3 scripts/studio_observe.py
python3 scripts/telemetry.py
python3 scripts/approvals.py
python3 scripts/capabilities.py
python3 scripts/budgets.py
python3 scripts/accept_studio.py target/debug/x-studio
python3 scripts/wiki.py --check
