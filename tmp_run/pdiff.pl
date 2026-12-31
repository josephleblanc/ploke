my ($o,$n)=@ARGV; my (%o,%n);
for ([$o,\%o],[$n,\%n]) { my($f,$h)=@$_; open F,$f; while(<F>){chomp; my @c=split /\t/; $h->{"$c[1]\t$c[2]"}=[$c[0],$c[5]]; } }
my %k; for (sort keys %o){ my($a,$b)=($o{$_},$n{$_}); if(!$b){$k{gone}++;next}
 my %a=map{$_=>1}split /,/,$a->[1]; my %b=map{$_=>1}split /,/,$b->[1];
 my $l=join ",",grep{!$b{$_}}sort keys %a; my $g=join ",",grep{!$a{$_}}sort keys %b; next if $a->[0] eq $b->[0] && $l eq '' && $g eq '';
 my $key="$a->[0]->$b->[0] lost[$l] new[$g]"; $k{$key}++; $e{$key}//=$_; }
print "$k{$_}\t$_\t$e{$_}\n" for sort {$k{$b}<=>$k{$a}} keys %k;
