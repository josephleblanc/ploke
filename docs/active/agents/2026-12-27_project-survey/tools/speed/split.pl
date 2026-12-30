# split.pl <from> <to> <jsonl>... : why the graph of one version takes more memory than that of another, from the `space` runs.
# By item: the items added at the old cost of an item, and the rest. By table: more rows at the old size, and larger rows.
use JSON::PP; use strict; use warnings; no warnings 'uninitialized'; my ($from,$to,@files)=@ARGV; my %s;
my @items=qw(const enum function macro module static struct trait type_alias union method assoc_const assoc_type impl import field variant);
for my $f (@files) { open my $h,'<',$f or die "$f: $!"; while (<$h>) { my $j=eval{decode_json($_)} or next; next unless $j->{what} eq 'space'; (my $v=$j->{version})=~s/^cmp-//; $s{$j->{plan}}{$v}=$j } }
print "| | items | graph, MB | from more items | from more for each item | bytes for each item |\n|---|---|---|---|---|---|\n"; my $tables='';
for my $p (grep{$s{$_}}qw(semver petgraph syn tokio serde anstream toml_edit objc2-quartz-core ash ploke)) { my ($old,$new)=@{$s{$p}}{$from,$to}; next unless $old&&$new;
  my @n=map{my $j=$_;my $n=0;$n+=($j->{rows}{$_}||[0])->[0]//0 for @items;$n}($old,$new); my @g=map{$_->{with_graph}-$_->{app_empty}}($old,$new); my $more=($n[1]-$n[0])*$g[0]/$n[0];
  my $few=$n[0]<50; printf "| `%s` | %d to %d | %.2f to %.2f | %s | %s | %.0f to %.0f |\n",$p,@n,@g,($few?('-','-'):(sprintf('%+.2f',$more),sprintf('%+.2f',$g[1]-$g[0]-$more))),map{1e6*$g[$_]/$n[$_]}0,1;
  my @t; my %names=map{$_=>1}(keys %{$old->{tables}},keys %{$new->{tables}});
  for my $t (keys %names) { my ($x,$y)=map{my $c=$_->{tables}{$t};$c&&$c->[1]=~/^-?\d+$/?$c:[0,0]}($old,$new); my $size=$x->[0]?$x->[1]/$x->[0]:0; my $rows=$x->[0]?($y->[0]-$x->[0])*$size:0;
    push @t,[$t,$y->[1]-$x->[1],$rows,$y->[1]-$x->[1]-$rows,$x->[0],$y->[0]] }
  @t=sort{abs($b->[1])<=>abs($a->[1])||$a->[0] cmp $b->[0]}@t; my $c=0;
  for (@t) { last if $c++>=($ENV{TOP}||8)||abs($_->[1])<2e4; my $only=!$_->[4]||!$_->[5]; $tables.=sprintf "| `%s` | `%s` | %d to %d | %+.2f | %s | %s |\n",$p,$_->[0],@$_[4,5],$_->[1]/1e6,$only?('only in one','-'):map{sprintf '%+.2f',$_/1e6}@$_[2,3] } }
print "\n| | table | rows | MB | from more rows | from larger rows |\n|---|---|---|---|---|---|\n$tables";
