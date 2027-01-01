#!/usr/bin/env bash
# Expands `modelled.rs`, `modelled_first.rs` and `known.rs` with other features of the packages that have the macros, and of those
# that they need. `is_same_with` in `src/known.rs` has the result. The packages have to be in the registry:
#
#     ./features.sh /tmp/features
#
# `same`: all features there. `other`: those that are known to change something, so each of these has to differ.
set -euo pipefail
cd "$(dirname "$0")"
files=$PWD
made=$1
export RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR="$made/target"

expand() { # name of the result, file, options, dependencies
    folder="$made/$1"
    mkdir -p "$folder"
    # With the first resolver, each package has one set of features.
    printf '[package]\nname = "%s"\nedition = "2024"\nresolver = "1"\n[lib]\npath = "%s"\n[workspace]\n[dependencies]\n%b' \
        "$2" "$files/$2.rs" "$4" > "$folder/Cargo.toml"
    (cd "$folder" && cargo rustc --offline --lib $3 -- -Zunpretty=expanded > text 2> errors)
}
compare() {
    lines=$(diff "$made/$1/text" "$made/$2/text" | grep -c '^[<>]' || true)
    echo "$1 and $2: $lines of $(wc -l < "$made/$1/text") lines differ"
}

below='syn = { version = "2", features = ["full", "extra-traits", "fold", "visit", "visit-mut"] }
quote = "1"
proc-macro2 = { version = "1", features = ["span-locations"] }
'
serde='serde = { version = "=1.0.230", features = ["derive"] }
thiserror = "=2.0.18"
'
expand modelled modelled "" "$serde"
expand modelled-same modelled "" "$serde$below"
expand modelled-other modelled "" "${serde}serde_derive = { version = \"=1.0.230\", features = [\"deserialize_in_place\"] }\n"
compare modelled modelled-same
compare modelled modelled-other

expand first modelled_first "" 'thiserror = "=1.0.69"\n'
expand first-same modelled_first "" "thiserror = \"=1.0.69\"\n$below"
compare first first-same

known() { # features of clap_derive, features of tracing-attributes
    cat <<END
async-trait = "=0.1.88"
clap = { version = "4.5", features = ["derive", "env", "string"] }
clap_derive = { version = "=4.5.49", features = [$1] }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "test-util"] }
tokio-macros = "=2.7.0"
tracing = "0.1"
tracing-attributes = { version = "=0.1.31", features = [$2] }
END
}
expand known known "--profile test" "$(known '' '')"
expand known-same known "--profile test" "$(known '"debug"' '"async-await"')\n$below"
expand known-other known "--profile test" "$(known '"unstable-v5", "raw-deprecated"' '')"
compare known known-same
compare known known-other
