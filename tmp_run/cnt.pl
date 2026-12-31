undef $/; my $t = <STDIN>;
$t =~ s/let group = match \(one\.kind, &one\.target\) \{\n\s*\(UseKind::Call, _\) => CALLS,\n\s*\(UseKind::Value, target\) if functions\.contains\(target\) => VALUES,\n\s*_ => continue,\n\s*\};/let group = match one.kind {
                UseKind::Call | UseKind::MethodCall => CALLS,
                UseKind::Value if functions.contains(&one.target) => VALUES,
                UseKind::Value
                | UseKind::Literal
                | UseKind::Pattern
                | UseKind::MacroCall
                | UseKind::Operator
                | UseKind::Type
                | UseKind::Impl => continue,
            };/ or die 1;
$t =~ s/                \(Some\(UseKind::MethodCall\), _\) => \(Outcome::Unknown, "`x\.name\(\)`"\),\n(                \(Some\(UseKind::Call\), Cause::Outside\(LinkGap::NotLoaded\(_\)\)\) => \{\n.*?\n                \}\n)/my $o=$1; $o =~ s{\(Some\(UseKind::Call\), Cause::Outside\(LinkGap::NotLoaded\(_\)\)\) => \{}{(\n                    Some(UseKind::Call | UseKind::MethodCall),\n                    Cause::Outside(LinkGap::NotLoaded(_)),\n                ) => \{}; $o . "                (Some(UseKind::MethodCall), _) => (Outcome::Unknown, \"`x.name()`\"),\n"/se or die 2;
$t =~ s/                _ => continue,\n(            \};\n            add\(CALLS)/                (
                    None
                    | Some(
                        UseKind::Value
                        | UseKind::Literal
                        | UseKind::Pattern
                        | UseKind::Operator
                        | UseKind::Type
                        | UseKind::Impl,
                    ),
                    _,
                ) => continue,\n$1/ or die 3;
print $t;
