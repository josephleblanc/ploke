# Lists every numbered rule of the Reference chapters and every function of the rustc files, so that none can be left out.
use strict; my $R="$ENV{REF}/reference-1.101/src"; my $C="$ENV{REF}/rust-1.101/compiler/rustc_resolve/src";
my @doc=qw(names.md names/namespaces.md names/scopes.md names/preludes.md names/name-resolution.md paths.md items/modules.md items/extern-crates.md items/use-declarations.md visibility-and-privacy.md expressions/path-expr.md);
my @src=qw(lib.rs def_collector.rs build_reduced_graph.rs imports.rs ident.rs macros.rs late.rs late/lang_items.rs late/weak_lang_items.rs effective_visibilities.rs);
for my $f (@doc){ open my $h,'<',"$R/$f" or die $f; while(<$h>){ print "R\t$1\t$f:$.\n" if /^r\[([^\]]+)\]/ } }
{ open my $h,'<',"$R/patterns.md"; while(<$h>){ print "R\t$1\tpatterns.md:$.\n" if /^r\[(patterns\.(?:ident|path)[^\]]*)\]/ } }
for my $f (@src){ open my $h,'<',"$C/$f" or die $f; my %n; while(<$h>){ next unless /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|unsafe\s+|async\s+)*fn\s+(\w+)/; my $n=$n{$1}++ ? "$1#$n{$1}" : $1; print "F\t$f\::$n\t$f:$.\n" } }
