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
if [[ -z ${MC_TEST_BINARY:-} ]]; then
    cargo build --locked
    export MC_TEST_BINARY="$PWD/target/debug/mycarrier"
fi
export MC_TEST_HOST="mx-$(openssl rand -hex 6).example.test"
export MC_TEST_IP="192.0.2.$((RANDOM % 254 + 1))"
"$MC_TEST_BINARY" init "$MC_TEST_HOST" "$MC_TEST_IP"
python3 tests/integration.py
