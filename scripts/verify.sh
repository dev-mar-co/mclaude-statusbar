#!/bin/sh
# Full verification. Missing optional tools are reported, never silently skipped.
set -eu
cd "$(dirname "$0")/.."

if cargo fmt --version >/dev/null 2>&1; then
    cargo fmt --check
else
    echo "AVISO: rustfmt ausente, formatacao NAO verificada (sudo apt install rustfmt)"
fi
if cargo clippy --version >/dev/null 2>&1; then
    cargo clippy --locked --offline --all-targets -- -D warnings
else
    echo "AVISO: clippy ausente, lint NAO verificado (sudo apt install rust-clippy)"
fi
RUSTFLAGS="${RUSTFLAGS:-} -D warnings" cargo test --locked --offline
if [ -f specs/001-statusbar/spec.md ]; then
    python3 -I scripts/check_traceability.py specs/001-statusbar/spec.md tests
else
    echo "AVISO: specs/001-statusbar/spec.md ausente, rastreabilidade NAO verificada"
fi
sh scripts/check_deps.sh
