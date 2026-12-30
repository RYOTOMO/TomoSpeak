#!/bin/sh
# Build & run the C ABI smoke test (tests/cabi/main.c) against the real
# header and the static library produced by `cargo build`.
set -e
cd "$(dirname "$0")/../.."

cargo build --lib

CC=${CC:-cc}
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT

# Native libs pulled in by the Rust deps: Opus (audiopus), PulseAudio (cpal),
# plus the usual pthread/dl/m.
AUDIO_LIBS=$(pkg-config --libs libpulse alsa 2>/dev/null || echo "-lpulse -lasound")
$CC -Wall -Wextra -Iinclude tests/cabi/main.c target/debug/libtomospeak_core.a \
    -lopus $AUDIO_LIBS -lpthread -ldl -lm -o "$OUT/cabi_test"
"$OUT/cabi_test"
