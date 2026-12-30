#!/usr/bin/perl
# steps.pl <exe> <samples> <ms of one round> [step to open] : time of a rescan by step, from samples taken during the rounds.
use strict; use warnings; no warnings "portable"; my ($exe, $file, $ms, $open) = @ARGV;
my (@stacks, %addr); open my $f, '<', $file or die;
while (<$f>) { my @a = split; next unless @a; push @stacks, \@a; my $i = 0; $addr{ $i++ ? sprintf("%x", hex($_) - 1) : $_ }++ for @a; }
open my $o, '>', "$file.addr" or die; print $o "$_\n" for sort keys %addr; close $o;
open my $p, '-|', "addr2line -a -f -i -C -s -e $exe < $file.addr" or die; my (%names, $now);
while (<$p>) { chomp; if (/^0x0*([0-9a-f]*)$/) { $now = $1 || '0'; next } my $fn = $_; <$p>; push @{ $names{$now} }, $fn; }
my @step = (
  ['links between packages', qr/link_packages/],
  ['write: import', qr/import_relations/],
  ['write: outdated vectors and words', qr/items_in_files|retracted_search_rows|leave_index/],
  ['old rows: lists of IDs', qr/add_lists|StoredCrates/],
  ['old rows: read from Cozo', qr/replace_crate::query|read_in_order|rows_starting_with/],
  ['compare', qr/Comparison>?::add|Table>?::changes|Sheet>?::settle|ParsedRows>?::settle/],
  ['link types', qr/resolve_types_of_trees|exports_of_library/],
  ['make rows', qr/write_graph|compare_parsed_graph|compare_crate/],
  ['macros of other packages', qr/read_macros|Packages>?::read/],
  ['link names, build tree', qr/merge_parsed_files|merge_targets/],
  ['macros: expand, read what they made', qr/visit_made_items|parser::expand::(Expansion|round|derive|rules)|Expansion>::|ploke_mbe/],
  ['parse files: text to syntax', qr/syn::parse|syn::parse_file|parse_str|token_stream|TokenBuffer|undecided_names/],
  ['parse files: visit', qr{CodeVisitor|open_file|OpenFile}],
  ['discovery, manifests, build script', qr{run_discovery_phase|build_script|Manifest|toml}],
  ['hash and read files', qr{FileHash>?::from_bytes|hash_bytes|blake3|read_to_string}],
  ['parse, rest', qr/syn_parser::/],
  ['store, rest', qr/store_crate/]);
my (%n, %in); my $all = 0;
for my $s (@stacks) { my $i = 0; my @fr = map { my $k = $i++ ? sprintf("%x", hex($_) - 1) : $_; @{ $names{$k} || ['?'] } } @$s;
  my $text = join "\n", @fr; my $hit = 'other'; for (@step) { if ($text =~ $_->[1]) { $hit = $_->[0]; last } } $n{$hit}++; $all++;
  if (defined $open && $hit =~ /$open/) { my %seen; $in{$_}++ for grep { !$seen{$_}++ } @fr } }
for ((map { $_->[0] } @step), 'other') { printf "%6.0f ms %5.1f%%  %s\n", $ms * ($n{$_} // 0) / $all, 100 * ($n{$_} // 0) / $all, $_ }
if (defined $open) { my $i = 0; for (sort { $in{$b} <=> $in{$a} } keys %in) { last if $i++ > 55; printf "%6.0f ms %s\n", $ms * $in{$_} / $all, substr($_, 0, 150) } }
