#!/bin/sh
# Build the wake word tuner for the setup page (firmware/web/lens-tune.wasm). Needs
# `rustup target add wasm32-unknown-unknown`. Run after changing tune/ or face-core's wake word code.
set -e
cd "$(dirname "$0")/.."
cargo build -p lens-tune --lib --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/lens_tune.wasm firmware/web/lens-tune.wasm
ls -l firmware/web/lens-tune.wasm
