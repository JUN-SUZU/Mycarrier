#!/bin/bash
# Keep the build machine's paths out of Rust diagnostics embedded in releases.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=$(pwd -P)
cargo_home=$(realpath -m "${CARGO_HOME:-$HOME/.cargo}")
flags=()
if [[ -n ${CARGO_ENCODED_RUSTFLAGS:-} ]]; then
    IFS=$'\x1f' read -r -a flags <<< "$CARGO_ENCODED_RUSTFLAGS"
elif [[ -n ${RUSTFLAGS:-} ]]; then
    read -r -a flags <<< "$RUSTFLAGS"
fi
# rustc applies the last matching prefix first.
flags+=("--remap-path-prefix=$HOME=/user" "--remap-path-prefix=$cargo_home=/cargo"
        "--remap-path-prefix=$repo=/mycarrier")
export CARGO_ENCODED_RUSTFLAGS
printf -v CARGO_ENCODED_RUSTFLAGS '%s\x1f' "${flags[@]}"
CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS%$'\x1f'}
cargo build --locked --release --target-dir target
for path in "$HOME/" "$cargo_home/" "$repo/"; do
    if LC_ALL=C grep -aFq -- "$path" target/release/mycarrier; then
        echo "Local build path found in release binary" >&2
        exit 1
    fi
done
