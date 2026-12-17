#!/bin/bash
set -euo pipefail

cargo llvm-cov --release --workspace --html --output-dir coverage/
cargo llvm-cov --release --workspace --lcov --output-path lcov.info
echo "Coverage report: coverage/html/index.html"
