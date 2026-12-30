#!/usr/bin/perl
# fold.pl <exe> <samples> : inclusive shares by function, and shares of leaf code.
use strict; use warnings; no warnings "portable";
my ($exe, $file) = @ARGV;
open my $f, '<', $file or die; my @stacks; my %addr;
while (<$f>) { my @a = split; next unless @a; push @stacks, \@a; my $i = 0; $addr{ $i++ ? sprintf("%x", hex($_) - 1) : $_ }++ for @a; }
my @all = sort keys %addr; open my $o, '>', "$file.addr" or die; print $o "$_\n" for @all; close $o;
open my $p, '-|', "addr2line -a -f -i -C -e $exe < $file.addr" or die; my (%names, $now);
while (<$p>) { chomp; if (/^0x0*([0-9a-f]*)$/) { $now = $1 || '0'; next } my $fn = $_; my $at = <$p>; $fn =~ s/::h[0-9a-f]{16}$//; push @{ $names{$now} }, $fn; }
my (%incl, %leaf, %own); my $n = @stacks;
for my $s (@stacks) {
  my $i = 0; my @fr = map { my $k = $i++ ? sprintf("%x", hex($_) - 1) : $_; @{ $names{$k} || ['?'] } } @$s;
  my %seen; $incl{$_}++ for grep { !$seen{$_}++ } @fr; $leaf{ $fr[0] }++;
  my ($own) = grep { /syn_parser|ploke|^syn|proc_macro2|quote/ } @fr; $own{ $own // '?' }++;
}
sub top { my ($t, $h, $k) = @_; print "== $t ($n samples)\n"; my $i = 0; for (sort { $h->{$b} <=> $h->{$a} } keys %$h) { last if $i++ >= $k; printf "%5.1f%%  %s\n", 100 * $h->{$_} / $n, substr($_, 0, 170); } }
top('inclusive', \%incl, 230); top('leaf', \%leaf, 45); top('first own frame', \%own, 60);
