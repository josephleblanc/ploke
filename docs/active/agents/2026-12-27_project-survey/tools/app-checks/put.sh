#!/usr/bin/env bash
# Copies the checks beside the tests of ploke-tui. Use: bash put.sh <folder of a checkout>
# The folder app_checks_data is left alone: the test `old_make`, run on the start version, writes it.
set -eu
from=$(cd "$(dirname "$0")" && pwd); to=$1/crates/ploke-tui/tests
rm -rf "$to/app_checks_parts"
cp "$from/app_checks.rs" "$from/run.sh" "$to/"
cp -r "$from/parts" "$to/app_checks_parts"
