#!/usr/bin/env bash
# Copies the checks beside the tests of ploke-tui. Use: bash put.sh <folder of a checkout>
set -eu
from=$(cd "$(dirname "$0")" && pwd); to=$1/crates/ploke-tui/tests
rm -rf "$to/app_checks_parts" "$to/app_checks_data"
cp "$from/app_checks.rs" "$from/run.sh" "$to/"
cp -r "$from/parts" "$to/app_checks_parts"; [ -d "$from/data" ] && cp -r "$from/data" "$to/app_checks_data" || true
