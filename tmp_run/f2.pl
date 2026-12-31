undef $/; my $f="crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/types/infer.rs"; open F,$f; my $t=<F>; close F;
$t =~ s|(                // Such as a conversion that is not read yet.\n                true => )self\.withhold_both\(from, to\),|$1 { self.log("CONV", from, to); self.withhold_both(from, to) }| or die 1;
$t =~ s|(                Same::No => \{\n)(                    self\.withhold_both\(ty, found\);\n                    self\.hole\(TypeGap::Join\))|$1                    self.log("JOIN", ty, found);\n$2| or die 2;
$t =~ s|(    /// Whether what the type is itself allows a conversion to another one.\n)|    fn log(&mut self, what: &str, from: TyAt, to: TyAt) {
        let known = !self.is_unknown(from) && !self.is_unknown(to);
        let (a, b) = (self.tree(from), self.tree(to));
        let text = format!("{} TO {}", self.impls.text(&a), self.impls.text(&b));
        eprintln!("{what} {} {:?} {}", if known { "known" } else { "part" }, self.code.owner, text.replace('\\n', " "));
    }

$1| or die 3;
open F,">$f"; print F $t; close F;
