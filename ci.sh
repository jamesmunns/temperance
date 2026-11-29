#!/usr/bin/env bash
# CI checks, runnable locally. With no arguments, runs every group.
#
# Usage: ./ci.sh [test] [no-std] [lint]
set -euo pipefail

cd "$(dirname "$0")"

NO_STD_TARGET=thumbv7em-none-eabihf
# Crates that build without `std`; the rest require it.
NO_STD_CRATES=(-p temperance -p demo-api -p udp-api)

run() {
    echo "::group::$*"
    "$@"
    echo "::endgroup::"
}

ci_test() {
    # `temperance` alone, so the demo crates don't turn `std` back on
    run cargo test -p temperance --no-default-features
    run cargo test --workspace
    run cargo test --workspace --all-features
}

ci_no_std() {
    run cargo build "${NO_STD_CRATES[@]}" --no-default-features --target "$NO_STD_TARGET"
    run cargo build "${NO_STD_CRATES[@]}" --no-default-features --features temperance/legacy-keys --target "$NO_STD_TARGET"
    run cargo clippy "${NO_STD_CRATES[@]}" --no-default-features --target "$NO_STD_TARGET" -- -D warnings
}

ci_lint() {
    run cargo fmt --all --check
    run cargo clippy -p temperance --no-default-features --all-targets -- -D warnings
    run cargo clippy --workspace --all-targets -- -D warnings
    run cargo clippy --workspace --all-features --all-targets -- -D warnings
    RUSTDOCFLAGS="-D warnings" run cargo doc --workspace --all-features --no-deps
}

if [ $# -eq 0 ]; then
    set -- test no-std lint
fi

for group in "$@"; do
    case "$group" in
        test) ci_test ;;
        no-std) ci_no_std ;;
        lint) ci_lint ;;
        *)
            echo "unknown group: $group (expected: test, no-std, lint)" >&2
            exit 1
            ;;
    esac
done
