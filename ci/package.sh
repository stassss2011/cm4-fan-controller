#!/usr/bin/env bash
set -euo pipefail

rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo install cargo-deb --version 3.8.0 --locked
cargo deb --locked

mkdir -p dist
cp target/debian/cm4-fan-controller_*_arm64.deb dist/
install -m 0755 target/release/cm4-fan-controller dist/cm4-fan-controller-linux-arm64
(
  cd dist
  sha256sum cm4-fan-controller-linux-arm64 cm4-fan-controller_*_arm64.deb > SHA256SUMS
)
