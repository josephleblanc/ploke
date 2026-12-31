# pkg.sh <name-version> <label of a gap>: shows the code with such a gap
D=~/bin-drops/pkg/$1; rm -rf $D; mkdir -p ~/bin-drops/pkg; cp -r $(ls -d ~/.cargo/registry/src/*/$1) $D; rm -f $D/Cargo.lock; mkdir -p $D/target
awk '/^\[/{skip = ($0 ~ /dev-dependencies/)} !skip' $D/Cargo.toml > $D/new && mv $D/new $D/Cargo.toml
rustc -vV | awk 'BEGIN{ORS="\\n"} 1' > $D/said; printf '{"outputs":{"1":{"stdout":"%s"}}}' "$(cat $D/said)" > $D/target/.rustc_info.json
target/debug/examples/show_types $D "$2"
