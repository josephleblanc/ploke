#!/usr/bin/perl
# under.pl <samples> <regex> <n> : inclusive shares (of all) of frames below the outermost frame that matches.
use strict; use warnings; no warnings "portable"; my ($exe, $file, $re, $k) = @ARGV; my @stacks; my %addr;
open my $f, '<', $file or die;
while (<$f>) { my @a = split; next unless @a; push @stacks, \@a; my $i = 0; $addr{ $i++ ? sprintf("%x", hex($_) - 1) : $_ }++ for @a; }
open my $o, '>', "$file.addr" or die; print $o "$_\n" for sort keys %addr; close $o;
open my $p, '-|', "addr2line -a -f -i -C -s -e $exe < $file.addr" or die; my (%names, $now);
while (<$p>) { chomp; if (/^0x0*([0-9a-f]*)$/) { $now = $1 || '0'; next } my $fn = $_; my $at = <$p>; $at =~ s/ .*//s; chomp $at; push @{ $names{$now} }, "$fn  $at"; }
my %n; my $hit = 0;
for my $s (@stacks) { my $i = 0; my @fr = map { my $k = $i++ ? sprintf("%x", hex($_) - 1) : $_; @{ $names{$k} || ['?'] } } @$s;
  my $last = -1; for (0..$#fr) { $last = $_ if $fr[$_] =~ /$re/ } next if $last < 0; $hit++; my %seen; $n{$_}++ for grep { !$seen{$_}++ } @fr[0..$last]; }
printf "== %s: %.1f%%\n", $re, 100 * $hit / @stacks; my $i = 0;
for (sort { $n{$b} <=> $n{$a} } keys %n) { last if $i++ >= $k; printf "%5.1f%% %s\n", 100 * $n{$_} / @stacks, substr($_, 0, 165) }
