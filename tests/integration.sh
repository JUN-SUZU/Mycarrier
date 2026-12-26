#!/bin/bash
# Run unprivileged. Uses a throwaway cluster, never the configured database.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$(pg_config --bindir):$PATH"
root=$(mktemp -d)
trap 'pg_ctl -D "$root/pg" -m immediate stop >/dev/null || :; rm -rf "$root"' EXIT
initdb --no-locale -E UTF8 -D "$root/pg" --auth=trust >/dev/null
pg_ctl -D "$root/pg" -l "$root/pg.log" -o "-c listen_addresses='' -k $root" start
export DATABASE_URL="host=$root dbname=postgres" MC_ROOT="$root" MC_TOKEN_FILE="$root/token"
export MC_MAP_SOCKET="$root/maps" MC_API_SOCKET="$root/api"
mkdir "$root/live" "$root/trash"
openssl rand -hex 32 > "$MC_TOKEN_FILE"
cargo build --locked
target/debug/mycarrier init mx.example.org 192.0.2.4
python3 tests/integration.py
