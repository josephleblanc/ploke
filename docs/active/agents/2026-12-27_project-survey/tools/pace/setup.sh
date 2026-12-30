#!/bin/bash
# Copies of the packages with a lock file, so that both tools find their dependencies.
mkdir -p ~/pace-in; cd ~/pace-in
for p in semver-1.0.27 ash-0.38.0+1.3.281 syn-2.0.100 tokio-1.52.3; do
  [ -d $p ] || { cp -r ~/.cargo/registry/src/*/$p .; chmod -R u+w $p; }
  (cd $p; ls Cargo.lock; cargo metadata --format-version 1 > /dev/null 2> meta.log; echo "$p metadata $?"; tail -2 meta.log; rm meta.log)
done
