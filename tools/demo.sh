#!/bin/sh
# Starts Kuvert with made-up mail, to look at or work on without an account.
# Dovecot, Python's websockets and the keyring are needed. Your own mail and
# settings are not touched: everything is in a directory that is removed.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
cargo build --locked --features demo
dir=$(mktemp -d)
mkfifo "$dir/hold"
sleep 100000 > "$dir/hold" &
hold=$!
trap 'kill $hold 2>/dev/null; sleep 1; rm -rf "$dir"' EXIT INT TERM
python3 tests/servers.py --demo < "$dir/hold" > "$dir/servers" &
python3 tests/goose.py --slow 0.01 < "$dir/hold" > "$dir/goose" &
until grep -q MAIL "$dir/servers" && [ -s "$dir/goose" ]; do sleep 0.1; done
printf '[goose]\nport = %s\n[provider]\ntype = "anthropic"\n' "$(cat "$dir/goose")" > "$dir/agent.toml"
mkdir -p "$dir/config/kuvert"
cat > "$dir/config/kuvert/config.toml" <<X
[oauth.google]
client_id = "123-demo.apps.googleusercontent.com"
client_secret = "x"
[oauth.microsoft]
client_id = "00000000-0000-4000-8000-000000000000"
X
env "$(grep KUVERT_TEST_SERVER "$dir/servers")" AI_AGENT_CONFIG="$dir/agent.toml" AI_ACP_SECRET=test \
    XDG_CONFIG_HOME="$dir/config" XDG_DATA_HOME="$dir/data" XDG_STATE_HOME="$dir/state" target/debug/kuvert
