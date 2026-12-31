t() { cargo test --locked -p syn_parser --lib does_not_depend 2>&1 | grep -E "^error|^test |panicked|left|right" -A6 | cut -c1-300; }
t; F=crates/ingest/syn_parser/src/resolve/impls/solve.rs; cp $F ~/bin-drops/s.keep; sed -i 's/&self.impls.shared.0\[way\]/{ let _ = way; \&self.impls.shared.0[0] }/' $F; echo "== with one cache"; t; cp ~/bin-drops/s.keep $F
