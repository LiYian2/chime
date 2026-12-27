#!/usr/bin/env bash
# Keep builder home paths and checkout locations out of distributable binaries.
set -euo pipefail
cd "$(dirname "$0")/.."
flags=${CARGO_ENCODED_RUSTFLAGS-}
if [[ -z ${CARGO_ENCODED_RUSTFLAGS+x} && -n ${RUSTFLAGS-} ]]; then
    flags=${RUSTFLAGS// /$'\x1f'}
fi
for mapping in "$HOME=/builder" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$PWD=/chime"; do
    flags="${flags:+$flags$'\x1f'}--remap-path-prefix=$mapping"
done
export CARGO_ENCODED_RUSTFLAGS="$flags"
exec cargo build --release --locked -p chime-desktop "$@"
