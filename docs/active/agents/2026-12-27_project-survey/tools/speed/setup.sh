#!/bin/bash
# setup.sh : on the build machine, puts the drivers in ~/keep and downloads the packages that are measured. Runs after
# the build of drv-merged. The drivers of the other versions come from cmp-perf/bin, so they are not built again.
set -e
here=$(cd "$(dirname "$0")" && pwd); to=${here%/docs/*}/cmp-perf; mkdir -p ~/keep ~/speed-sources
for packed in "$to"/bin/cmp-*.gz; do
  name=$(basename "$packed" .gz); [ -x ~/keep/$name ] || { gunzip -c "$packed" > ~/keep/$name; chmod +x ~/keep/$name; }
done
built="${CARGO_TARGET_DIR:-/home/dev/cmp-target}/release/cmp-merged"
[ -x "$built" ] || { echo "drv-merged is not built"; exit 1; }
cp "$built" ~/keep/
if ! ls -d ~/.cargo/registry/src/*/objc2-quartz-core-0.3.2 ~/.cargo/registry/src/*/anstream-1.0.1 > /dev/null 2>&1; then
  cp "$here/fetch.toml" ~/speed-sources/Cargo.toml; touch ~/speed-sources/main.rs; (cd ~/speed-sources && cargo fetch 2>&1 | tail -1)
fi
ls ~/keep
