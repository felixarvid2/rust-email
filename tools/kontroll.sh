#!/bin/sh
# Everything that is checked before a new version. Dovecot and Python's
# websockets are needed for the tests of the engine.
set -eu
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --features kuvert-core/test-server -- -D warnings
cargo test --locked --workspace --features kuvert-core/test-server
desktop-file-validate data/se.kuvert.Kuvert.desktop
appstreamcli validate --no-net data/se.kuvert.Kuvert.metainfo.xml
cargo build --release --locked
# The way in for the tests must not be in what is installed
if grep -aq KUVERT_TEST_SERVER target/release/kuvert; then
    echo "The test server is in the release build" >&2
    exit 1
fi
