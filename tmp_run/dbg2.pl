undef $/; my $f="crates/ingest/syn_parser/src/resolve/impls.rs"; open F,$f; my $t=<F>; close F;
$t =~ s|Doubt::Macro\(_\) => "macro call".to_string\(\)|Doubt::Macro(id) => format!("macro call {id}")| or die "a";
$t =~ s|(        for \(package, call\) in calls \{\n)|$1            if matches!(call.outcome, CallOutcome::Gap(_)) { eprintln!("GAP {} {} place {:?} outcome {:?} out {}", call.id, call.path.join("::"), call.place, call.outcome, without.contains(&call.id.into())); }\n| or die "b";
open F,">$f"; print F $t; close F;
