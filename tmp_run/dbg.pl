undef $/; my $f="crates/ingest/syn_parser/src/resolve/impls.rs"; open F,$f; my $t=<F>; close F;
$t =~ s|(impls\.unread\.calls\.push\(\(package, call\.id\)\);)|$1 eprintln!("UNREAD package {package} path {} place {:?} outcome {:?}", call.path.join("::"), std::mem::discriminant(&call.place), call.outcome);| or die "a";
open F,">$f"; print F $t; close F;
$f="crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/names.rs"; open F,$f; $t=<F>; close F;
$t =~ s|(        let own = match &paths\[\.\.\] \{\n)|        if let [path] = &paths[..] && path.last().is_some_and(\|n\| n == "new") { static O: std::sync::Once = std::sync::Once::new(); O.call_once(\|\| eprintln!("GIVEN new {}", self.names.impls.may_have("new"))); }\n$1| or die "b";
open F,">$f"; print F $t; close F;
