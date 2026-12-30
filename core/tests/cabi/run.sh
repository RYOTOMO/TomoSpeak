#!/bin/sh
# Build & run the C ABI smoke test (tests/cabi/main.c) against the real
# header and the static library produced by `cargo build`.
set -e
cd "$(dirname "$0")/../.."

cargo build --lib

CC=${CC:-cc}
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT

$CC -Wall -Wextra -Iinclude tests/cabi/main.c target/debug/libtomospeak_core.a \
    -lopus -lpthread -ldl -lm -o "$OUT/cabi_test"
"$OUT/cabi_test"
