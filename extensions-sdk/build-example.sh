#!/bin/sh
# Builds the example extension's WebAssembly module next to its manifest.
set -e
cd "$(dirname "$0")"
# The module is committed and public: keep the builder's home folder out of the paths in it.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/build"
cargo build --release --target wasm32-unknown-unknown -p example-hello
if grep -qF "$HOME/" target/wasm32-unknown-unknown/release/example_hello.wasm; then
    echo "The module still contains your home folder path; not copied." >&2
    exit 1
fi
cp target/wasm32-unknown-unknown/release/example_hello.wasm examples/hello/ext.wasm
ls -l examples/hello/ext.wasm
