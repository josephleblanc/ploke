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

# The impls of derives, with their bodies.
{
    rustc --version
    echo "RUSTC_BOOTSTRAP=1 rustc --edition 2024 -Zunpretty=expanded derives.rs"
    rustc --edition 2024 -Zunpretty=expanded derives.rs 2>/dev/null
} > derives.txt
save derives_rejected 2024 --error-format=short

# Leaves out what stands in the functions.
without_bodies() {
    awk '
        inside { if ($0 == end) { inside = 0; print } ; next }
        /^ *(pub(\([a-z]+\))? )?fn / { is_head = 1; end = $0; sub(/[^ ].*/, "}", end) }
        { print }
        is_head && /\{$/ { is_head = 0; inside = 1 }
        is_head && /[};]$/ { is_head = 0 }
    '
}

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
