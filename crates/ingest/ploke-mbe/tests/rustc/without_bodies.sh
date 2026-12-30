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
