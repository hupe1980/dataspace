# CI sets this for every job. A local gate that does not deny warnings cannot
# reproduce a CI failure.
export RUSTFLAGS := "-D warnings"

default: ci

# Everything CI gates on, runnable locally (site aside).
ci: test lint deny

# Check the tools the recipes need.
doctor:
    #!/usr/bin/env bash
    set -uo pipefail
    for tool in cargo rustup just zola cargo-deny; do
        if command -v "$tool" >/dev/null; then echo "ok       $tool"; else echo "missing  $tool"; fi
    done
    rustup toolchain list | grep -q '^1.85.0' && echo "ok       rust 1.85.0 (MSRV)" || echo "missing  rustup toolchain install 1.85.0"
    rustup toolchain list | grep -q '^nightly' && echo "ok       nightly (docs)" || echo "missing  rustup toolchain install nightly"
    rustup target list --installed | grep -q '^wasm32-unknown-unknown' && echo "ok       wasm32-unknown-unknown (no_std build)" || echo "missing  rustup target add wasm32-unknown-unknown"

# The `testing` feature turns on the pair-based tests: every feature, every toolchain.
test:
    cargo test --locked --all-features
    cargo +1.85.0 test --locked --all-features
    # no_std: the library builds for a target without `std`.
    cargo build --locked --lib --target wasm32-unknown-unknown
    # The example connector's own tests.
    cargo test --locked --manifest-path examples/connector/Cargo.toml

lint:
    cargo fmt --all -- --check
    cargo clippy --locked --all-targets --all-features -- -D warnings
    # As docs.rs builds it: nightly, every feature, `--cfg docsrs`.
    RUSTDOCFLAGS="-D warnings --cfg docsrs" cargo +nightly doc --locked --all-features --no-deps
    # The crate as published builds on its own (dirty: a local tree has uncommitted work).
    cargo package --locked --allow-dirty
    # The example connector, a crate of its own.
    cargo fmt --manifest-path examples/connector/Cargo.toml -- --check
    cargo clippy --locked --manifest-path examples/connector/Cargo.toml --all-targets -- -D warnings

fmt:
    cargo fmt --all
    cargo fmt --manifest-path examples/connector/Cargo.toml

# Licences, advisories, sources (deny.toml).
deny:
    cargo deny --all-features check

# The documentation site (site/).
site:
    zola --root site build

# The example connector (examples/connector) on localhost:8080. DSP_* variables configure it.
connector *args:
    cargo run --locked --manifest-path examples/connector/Cargo.toml {{args}}

# The DSP TCK (v1.0.3, pinned by digest) against the example connector in both roles, in
# Docker through testcontainers: examples/connector/tests/tck.rs.
tck:
    cargo test --locked --manifest-path examples/connector/Cargo.toml --test tck -- --ignored --nocapture