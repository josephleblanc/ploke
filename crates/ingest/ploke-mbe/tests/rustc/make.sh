#!/bin/sh
# Saves what rustc makes of the files here: `sh make.sh` in this folder. The first two lines of each result say with
# what it was made. `RUSTC_BOOTSTRAP=1` lets the stable rustc show its expansions.
export RUSTC_BOOTSTRAP=1

save() {
    command="rustc --edition $2 --emit metadata -o /tmp/ploke-mbe-expansions $3 $1.rs"
    rustc --version > "$1.txt"
    echo "RUSTC_BOOTSTRAP=1 $command" >> "$1.txt"
    # Without the lines that show the source.
    $command 2>&1 | sed '/^ *[0-9]* *|/d' >> "$1.txt"
}

save accepted 2024 -Ztrace-macros
save accepted_2018 2018 -Ztrace-macros
save unstable 2024 -Ztrace-macros
save rejected 2024 --error-format=short
save rejected_unstable 2024 --error-format=short

# Only which rule matched: `line: kind=rule`, or `kind=error`.
save starts 2024 -Ztrace-macros
awk '
    NR <= 2 { print }
    / --> / { split($2, place, ":"); line = place[2] }
    /expanding `as_/ {
        kind = $4; sub("`as_", "", kind); sub("!", "", kind)
        found[line, kind] = "error"
        if (!(line in lines)) { lines[line]; order[++count] = line }
        kinds[line] = kinds[line] " " kind
    }
    /note: to ``/ { if (kind) found[line, kind] = "first"; kind = "" }
    /note: to `const _/ { if (kind) found[line, kind] = "second"; kind = "" }
    END {
        for (at = 1; at <= count; at++) {
            line = order[at]
            text = line ":"
            number = split(kinds[line], names, " ")
            for (k = 1; k <= number; k++) text = text " " names[k] "=" found[line, names[k]]
            print text
        }
    }
' starts.txt > starts.table && mv starts.table starts.txt

# The impls of derives, with their code. `STANDARD_RELEASE` in `src/standard.rs` needs such a file.
{
    rustc --version
    echo "RUSTC_BOOTSTRAP=1 rustc --edition 2024 -Zunpretty=expanded derives.rs"
    rustc --edition 2024 -Zunpretty=expanded derives.rs 2>/dev/null
} > "derives_$(rustc --version | cut -d " " -f 2).txt"
save derives_rejected 2024 --error-format=short

. ./without_bodies.sh

# The impls of derives from packages: `modelled file dependencies`. It needs these versions in the registry.
modelled() {
    folder=/tmp/ploke-mbe-$1
    mkdir -p "$folder"
    printf "[package]\nname = \"$1\"\nedition = \"2024\"\n[lib]\npath = \"$PWD/$1.rs\"\n[workspace]\n[dependencies]\n$2" \
        > "$folder/Cargo.toml"
    {
        rustc --version
        echo "RUSTC_BOOTSTRAP=1 cargo rustc -- -Zunpretty=expanded, with $2"
        cargo rustc --offline --manifest-path "$folder/Cargo.toml" -- -Zunpretty=expanded | without_bodies
    } > "$1.txt"
    rm -r "$folder"
}
modelled modelled "serde = { version = \"=1.0.230\", features = [\"derive\"] }\nthiserror = \"=2.0.18\""
modelled modelled_first "thiserror = \"=1.0.69\""

# What the macros of `src/known.rs` make, in a build of the tests since `#[tokio::test]` makes nothing in another one. An impl
# in a function counts too, so the bodies stay. Then the packages with the versions that Cargo took.
known() {
    folder=/tmp/ploke-mbe-known
    mkdir -p "$folder"
    cat > "$folder/Cargo.toml" <<END
[package]
name = "known"
edition = "2024"
[lib]
path = "$PWD/known.rs"
[workspace]
[dependencies]
async-trait = "=0.1.88"
clap = { version = "4.5", features = ["derive", "env", "string"] }
clap_derive = "=4.5.49"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "test-util"] }
tokio-macros = "=2.7.0"
tracing = "0.1"
tracing-attributes = "=0.1.31"
END
    {
        rustc --version
        echo "RUSTC_BOOTSTRAP=1 cargo rustc --lib --profile test -- -Zunpretty=expanded"
        cargo rustc --offline --lib --profile test --manifest-path "$folder/Cargo.toml" -- -Zunpretty=expanded \
            | sed "s|$PWD/||"
    } > known.txt
    awk '/^name = /{ name = $3 } /^version = /{ print name, $3 }' "$folder/Cargo.lock" | tr -d '"' \
        | grep -E '^(async-trait|clap_derive|tokio-macros|tracing-attributes) ' > known_versions.txt
    rm -r "$folder"
}
known

# The derives of ploke itself, for `own.rs`. The model counts for one source of them: see `ModelledDerive::SOURCES`.
own() {
    folder=/tmp/ploke-mbe-own
    macros="$PWD/../../../../../proc_macros"
    mkdir -p "$folder"
    cat > "$folder/Cargo.toml" <<END
[package]
name = "own"
edition = "2021"
[lib]
path = "$PWD/own.rs"
[workspace]
[features]
default = ["test_tables"]
test_tables = []
[dependencies]
derive_test_helpers = { path = "$macros/syn_parser/derive_test_helpers" }
ploke-db-derive = { path = "$macros/ploke-db-derive" }
syn_parser_macros = { path = "$macros/syn_parser/syn_parser_macros" }
END
    # The same versions of `syn`, `quote` and the others as in the workspace
    cp ../../../../../Cargo.lock "$folder/Cargo.lock"
    {
        rustc --version
        echo "RUSTC_BOOTSTRAP=1 cargo rustc -- -Zunpretty=expanded"
        cargo rustc --offline --manifest-path "$folder/Cargo.toml" -- -Zunpretty=expanded | without_bodies
    } > own.txt
    rm -r "$folder"
}
own
