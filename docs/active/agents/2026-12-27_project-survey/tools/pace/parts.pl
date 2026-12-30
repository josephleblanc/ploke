#!/usr/bin/perl
# parts.pl <samples> : each sample goes to the first category that a frame matches, from the leaf outwards.
# Needs <samples>.names, written here from addr2line. Second column: allocator and memcpy inside it.
use strict; use warnings; no warnings "portable";
my ($exe, $file) = @ARGV; my @stacks; my %addr;
open my $f, '<', $file or die;
while (<$f>) { my @a = split; next unless @a; push @stacks, \@a; my $i = 0; $addr{ $i++ ? sprintf("%x", hex($_) - 1) : $_ }++ for @a; }
open my $o, '>', "$file.addr" or die; print $o "$_\n" for sort keys %addr; close $o;
open my $p, '-|', "addr2line -a -f -i -C -e $exe < $file.addr" or die; my (%names, $now);
while (<$p>) { chomp; if (/^0x0*([0-9a-f]*)$/) { $now = $1 || '0'; next } my $fn = $_; <$p>; push @{ $names{$now} }, $fn; }
my @cat = (
 ['lex (proc_macro2)', qr/proc_macro2::parse::token_stream|<proc_macro2::(imp::)?TokenStream as core::str|proc_macro2::fallback::TokenStream::from_str/],
 ['token buffer of syn', qr/TokenBuffer>?::(new2|recursive_new)/],
 ['print tokens to text', qr/proc_macro2.*Display>::fmt|TokenStream as .*ToString|Display for/],
 ['sha1', qr/sha1_smol|new_v5/],
 ['AST back to tokens', qr/to_token_stream|to_tokens/],
 ['tracking_hash, rest', qr/TrackingHash>?::generate/],
 ['node IDs, rest', qr/NodeId>?::generate_synthetic|generate_synthetic_node_id/],
 ['type IDs, rest', qr/type_id_input|TypeIdInput/],
 ['get_or_create_type', qr/get_or_create_type|get_or_create_trait_ref/],
 ['macro: rules read', qr/Rules>?::(read|new|parse)|ploke_mbe::rules::.*read/],
 ['macro: tokens of file', qr/ploke_mbe::tokens::Tokens>?::(new|read)|ploke_mbe::tokens/],
 ['macro: expand', qr/ploke_mbe/],
 ['read file', qr/fs::read_to_string|std::fs::/],
 ['syn parse', qr/syn::parse_file|parse_str|syn1::parse_file|syn::parse/],
 ['check syntax', qr/supported_syntax|cfg_attr|undecided/],
 ['hash of file', qr/FileHash/],
 ['visit, rest', qr/code_visitor|VisitorState|visit_made_items/],
 ['open_file, rest', qr/visitor::open_file/],
 ['expansion, rest', qr/parser::expand/],
 ['merge: clone', qr/CodeGraph as core::clone|ParsedCodeGraph as core::clone/],
 ['merge: unique', qr/check_unique/],
 ['merge: link imports', qr/link_imports/],
 ['merge: index', qr/GraphIndex/],
 ['merge: tree', qr/build_module_tree|tree_of_target|ModuleFiles/],
 ['merge, rest', qr/merge_targets|merge_parsed/],
 ['link types: names', qr/ModuleNames>?::new/],
 ['link types', qr/type_resolution_v2/],
 ['discovery', qr/discovery/],
 ['drop of AST', qr/drop_in_place.*syn::/],
 ['open_package, rest', qr/open_package|parse_package|parse_input/],
 ['rayon', qr/rayon/],
);
my (%n, %m); my $all = @stacks;
for my $s (@stacks) { my $i = 0; my @fr = map { my $k = $i++ ? sprintf("%x", hex($_) - 1) : $_; @{ $names{$k} || ['?'] } } @$s;
  my $c = 'other'; F: for my $fr (@fr) { for (@cat) { if ($fr =~ $_->[1]) { $c = $_->[0]; last F } } }
  $n{$c}++; $m{$c}++ if $fr[0] eq '??' || $fr[0] =~ /alloc/; }
printf "%-26s %6s %6s\n", 'part', 'all', 'libc'; printf "%-26s %5.1f%% %5.1f%%\n", $_, 100 * $n{$_} / $all, 100 * ($m{$_} // 0) / $all for sort { $n{$b} <=> $n{$a} } keys %n;
