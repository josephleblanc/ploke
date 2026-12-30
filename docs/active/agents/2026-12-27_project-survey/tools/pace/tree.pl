#!/usr/bin/perl
# tree.pl <exe> <samples> <root regex> <min %> [own regex] : call tree below the outermost frame that matches, own frames only.
use strict; use warnings; no warnings "portable"; my ($exe, $file, $re, $min, $own) = @ARGV; $own //= 'ploke_|syn_parser|cozo|mbe|insert_relation|put_row|key_and_vals|transform_|commit|encode|import_rel|link|::put|libc|drop_glue';
my (@stacks, %addr);
open my $f, '<', $file or die;
while (<$f>) { my @a = split; next unless @a; push @stacks, \@a; my $i = 0; $addr{ $i++ ? sprintf("%x", hex($_) - 1) : $_ }++ for @a; }
open my $o, '>', "$file.addr" or die; print $o "$_\n" for sort keys %addr; close $o;
open my $p, '-|', "addr2line -a -f -i -C -s -e $exe < $file.addr" or die; my (%names, $now);
while (<$p>) { chomp; if (/^0x0*([0-9a-f]*)$/) { $now = $1 || '0'; next } my $fn = $_; <$p>; $fn =~ s/<[^<>]*>//g for 1..6; push @{ $names{$now} }, $fn; }
my %t; my $n = @stacks;
for my $s (@stacks) { my $i = 0; my @fr = reverse map { my $k = $i++ ? sprintf("%x", hex($_) - 1) : $_; @{ $names{$k} || ['?'] } } @$s;
  my ($at) = grep { $fr[$_] =~ /$re/ } 0..$#fr; next unless defined $at; my $path = ''; my $last = '';
  my @p; for (@fr[$at..$#fr]) { next unless /$own/ && $_ ne $last; $last = $_; push @p, substr($_, 0, 90); } push @p, "[libc]" if $fr[-1] eq '??' || $fr[-1] eq '?';
  my $k = ''; for (@p) { $k .= "\t$_"; $t{$k}++; } }
sub show { my ($pre, $d) = @_; for my $k (sort { $t{$b} <=> $t{$a} } grep { index($_, "$pre\t") == 0 && substr($_, length($pre) + 1) !~ /\t/ } keys %t) { my $x = 100 * $t{$k} / $n; next if $x < $min; my ($name) = $k =~ /([^\t]*)$/; printf "%5.1f%% %s%s\n", $x, '  ' x $d, $name; show($k, $d + 1); } }
show('', 0);
