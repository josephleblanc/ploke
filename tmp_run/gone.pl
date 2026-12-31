# gone.pl: each (target, user) that is gone from body_user, and what the places of its links have now
use strict; my ($B,$A)=("$ENV{HOME}/packages/before","$ENV{HOME}/packages/after");
my (%sum,@show,$cut);
sub links { my $t=shift; my @l; # [kind,answer,what..,[[a,b],..]]
  my ($depth,$start,$q)=(0,0,0);
  for my $i (0..length($t)-1){ my $c=substr($t,$i,1); if($c eq '"'){$q=!$q} next if $q;
    if($c eq '['){$depth++; $start=$i if $depth==2} if($c eq ']'){ push @l,substr($t,$start,$i-$start+1) if $depth==2; $depth-- } }
  @l }
sub places { my $l=shift; $l=~/,(\[\[.*\]\])\]$/ ? ($1=~/\[(\d+,\d+)\]/g) : () }
for my $f (glob "$B/*.rows.gz"){ my ($n)=$f=~m#([^/]+)\.rows\.gz$#; my (%u,%b);
  for my $s ([$B,0],[$A,1]){ open my $h,"-|","gzip -dc $s->[0]/$n.rows.gz" or die;
    my $sec=""; while(<$h>){ chomp; if(/^\@(\w+)/){$sec=$1; next} my @c=split /\t/;
      if($sec eq "body_user"){ $u{"$c[0]\t$c[1]"}[$s->[1]]=1 } elsif($sec eq "body"){ $b{$c[0]}[$s->[1]]=[@c[1..$#c]] } } }
  for my $k (grep { $u{$_}[0] && !$u{$_}[1] } keys %u){ my($t,$o)=split /\t/,$k; my($was,$now)=@{$b{$o}||[]}; if(index($was->[1]//"",$t)<0){$cut++; next}
    my @old=grep { index($_,$t)>=0 } links($was->[1]); my @p=map{places($_)}@old; my ($kind)=map{/^\["(\w+)","(\w+)"/?"$1 $2":"?"}@old;
    for my $p (@p){ my @r; for my $i (1..3){ my $name=("","link","outside","gap")[$i]; for my $l (links($now->[$i]//"[]")){ push @r,"$name ".($i==3?($l=~/^\["\w+","(\w+)"/)[0]:($l=~/^\["\w+","(\w+)"/)[0]) if index($l,"[$p]")>=0 } }
      my %s; my $r=join ", ",grep{!$s{$_}++} sort @r; $r=((join "",@{$now||[]})=~m{\.\.\d+ bytes}?"cut off":"NOTHING") if $r eq ""; $sum{"$kind -> $r"}++; push @show,"$n $o $t $p: $kind -> $r" if $r eq "NOTHING"||$kind=~/ One$/; } } }
print "cut rows: ",$cut//0,"\n"; print "$sum{$_}\t$_\n" for sort {$sum{$b}<=>$sum{$a}} keys %sum; print "$_\n" for @show;
