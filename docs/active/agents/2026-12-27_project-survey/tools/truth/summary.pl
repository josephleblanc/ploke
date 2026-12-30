# summary.pl <output of `compare`> : how often each difference occurs, in how many packages, with one example.
# Read NODE_ONLY_X, EDGE_ONLY_X, TLINK_ONLY_X, ROW_ONLY_X first: what the version x has and y does not.
use strict; my(%n,%c,%p,%e); while(<>){ chomp; my @f=split /\t/; if($f[0] eq 'N'){ $n{$f[1]}+=$f[3]; next } my $k="$f[0]\t$f[1]"; $c{$k}++; $p{$k}{$f[2]}=1; $e{$k}//="$f[2] ".substr($f[3],0,170) if $f[0] ne 'NEW' }
print "N\t$_\t$n{$_}\n" for sort keys %n; print "$_\t$c{$_}\t".(keys %{$p{$_}})." packages\t$e{$_}\n" for sort keys %c;
