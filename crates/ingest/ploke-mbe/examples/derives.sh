#!/bin/sh
# Makes the two files that `derives.rs` compares, for downloaded packages: `sh derives.sh <folder> <name-version>..`.
# The folder gets `<name-version>.kept.rs` and `<name-version>.rustc.rs`. They hold the library with default features,
# or with those in `$FEATURES`. Cargo loads the packages that it uses into that folder, and not into its own cache.
set -e
folder=$1
shift

# Build scripts look for a nightly compiler, so only the call that prints may act as one.
wrapper=$folder/rustc
cat > "$wrapper" <<'END'
#!/bin/sh
case "$*" in *unpretty*) export RUSTC_BOOTSTRAP=1 ;; esac
exec "$@"
END
chmod +x "$wrapper"
mkdir -p "$folder/cargo"

expand() { # <package> <kind> <option for rustc>..
    name=$1 kind=$2
    shift 2
    manifest=$folder/$name.$kind/Cargo.toml
    # It ends with an error if a package's derive is missing or has lost its attributes, but shows the file before.
    CARGO_HOME=$folder/cargo RUSTC_WORKSPACE_WRAPPER=$wrapper CARGO_TARGET_DIR=$folder/target cargo rustc --lib \
        --manifest-path "$manifest" --features "$FEATURES" -- -Zunpretty=expanded "$@" \
        > "$folder/$name.$kind.rs" 2> "$folder/$name.$kind.log" || true
    test -s "$folder/$name.$kind.rs" || echo "$name.$kind: nothing, see $folder/$name.$kind.log"
}

for name; do
    for kind in kept rustc; do
        copy=$folder/$name.$kind
        rm -rf "$copy"
        cp -r "$HOME"/.cargo/registry/src/*/"$name" "$copy" || continue 2
        rm -f "$copy/Cargo.lock"
        # Outside of any workspace.
        printf "\n[workspace]\n" >> "$copy/Cargo.toml"
    done
    find "$folder/$name.kept" -name '*.rs' -exec perl -pi -e 's/\bderive\(/ploke::derive(/g' {} +
    expand "$name" rustc
    expand "$name" kept -Zcrate-attr='feature(register_tool)' -Zcrate-attr='register_tool(ploke)'
done
