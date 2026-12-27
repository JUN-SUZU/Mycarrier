#!/bin/bash
# Package the release binary and tracked deployment materials only.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/build-release.sh
mkdir -p target/dist
stage=$(mktemp -d target/dist/.stage.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
archive=mycarrier-linux-x86_64.tar.gz
git ls-files -z -- deploy README.md docs LICENSE tests/check-autoconfig.py > "$stage/files"
printf '%s\0' target/release/mycarrier >> "$stage/files"
while IFS= read -r -d '' path; do
    [[ -f $path && ! -L $path ]] || { echo "Expected a regular file: $path" >&2; exit 1; }
    case "${path##*/}" in
        *.key|*.pem|*.p12|*.pfx|*.env|.env.*|*.log|*.dump|*.sql|token)
            echo "Unexpected sensitive file type: $path" >&2; exit 1 ;;
    esac
done < "$stage/files"
tar --owner=0 --group=0 --numeric-owner --mode='go-w' --mtime="@$(git log -1 --format=%ct)" \
    --no-recursion -czf "$stage/$archive" --null -T "$stage/files"
(
    cd "$stage"
    sha256sum "$archive" > SHA256SUMS
    sha256sum --check SHA256SUMS
)
mv "$stage/$archive" "$stage/SHA256SUMS" target/dist/
