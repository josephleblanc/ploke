# renamed.pl <output of `compare`> : of the nodes that y lacks, how many it has under another ID: a new node of the same package, kind, file and name,
# where the prefix of a crate (`crate::`, `::lamp::`) in a type does not count. Also says how many of them were written in a file.
use strict; my(%h,$written,$same,$left,@e);
while(<>){ chomp; my @f=split /\t/; next unless $f[0]=~/^NODE_ONLY_([XY])/; my($s,$w)=($1,$f[3]); $written++ if $s eq 'X' && $w=~/@\S+:\d+-\d+/; $w=~s/:\d+-\d+.*$/:/;
  if($w=~/^(\S+ .*?)</){ my($q,$t)=($1,substr($w,length $1)); 1 while $t=~s/(?<![\w:])(?:crate|::\w+|\w+)::(?=\w)//g; $w=$q.$t } $h{$s}{"$f[2]\t$w"}++ }
for(sort keys %{$h{X}}){ my($x,$y)=($h{X}{$_},$h{Y}{$_}//0); $same+=$x<$y?$x:$y; if($x>$y){ $left+=$x-$y; push @e,$_ } }
printf "N\t%s\t%d\n",@$_ for ['renamed',$same],['really_lost',$left],['written_lost',$written]; print "LEFT\t$_\n" for @e[0..($#e<19?$#e:19)];
