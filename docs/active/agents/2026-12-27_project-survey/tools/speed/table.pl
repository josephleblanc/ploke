# table.pl <jsonl>... : the table in Markdown, medians of all runs. The last column: how much more merged needs
# than the better of nomon and wren. ONLY with another name of `prepare.sh` adds a column for it. SPREAD=1 adds the lowest and highest value, SUMMARY=1 the main lines only, ONLY="nomon merged" those versions,
# MARK="semver syn" puts a star at packages where the times of merged are from an earlier commit.
use JSON::PP; use strict; use warnings; no warnings 'uninitialized'; my (%d, @order, %seen, %rows, %bytes, %groups, %repeats);
my @V = split " ",$ENV{ONLY}||"start nomon wren merged"; my @W = grep{!/^(start|nomon|wren|nomon-again)$/}@V; my @to = map{"$_ to the better"}@W;
sub put { my ($p,$k,$v,$x)=@_; return unless defined $x; push @order,[$p,$k] unless $seen{$p}{$k}++; push @{$d{$p}{$k}{$v}},$x }
my @code=qw(const enum function macro module static struct trait type_alias union method assoc_const assoc_type);
for my $f (@ARGV) { open my $h,'<',$f or die "$f: $!"; while (<$h>) { next unless /^\{/; my $j=eval{decode_json($_)} or next;
  (my $v=$j->{version})=~s/^cmp-//; my ($p,$what,$mode)=@$j{qw(plan what mode)};
  # Runs with another setting are packages of their own in the table.
  $p.=", vectors of $j->{dims}" if ($j->{dims}||384)!=384; $p.=", no vector index" if $j->{no_index};
  if ($what=~/^(actions|store)$/ && $mode eq 'time') {
    my $i=$j->{index}; my $s=$i->{spans}; my ($r,$b)=($s->{'Indexer::run'},$s->{process_batch}//$s->{embed_batch});
    if ($what eq 'actions') { put($p,'index until search ready, ms',$v,$r->{to});
      my $c=$s->{next_batch}{ms}; put($p,'- collect items, ms',$v,$c);
      # Merged makes the keyword index first, and with it goes the list of the items without a vector.
      my $first=$r->{to}-$b->{to}<1; my $from=$first?$s->{next_batch}{from}:$r->{from};
      put($p,"- vectors, ms",$v,$b->{to}-$from-$c); put($p,"- keyword index, ms",$v,$first?$from-$r->{from}:$r->{to}-$b->{to});
      put($p,'index, CPU ms',$v,$i->{cpu_ms});
    } else { put($p,'index without vectors, ms',$v,$i->{ms}); put($p,'- keyword index, ms',$v,$j->{keyword_index}{ms}) }
    put($p,'index: peak memory, MB',$v,$i->{peak_mb}); put($p,'index: memory at rest, MB',$v,$i->{rest_mb});
    my $n=0; for my $e (@{$j->{edits}||[]}) { my $k=$n++?'edit in the largest crate':'edit';
      if ($e->{unseen}) { put($p,"$k until search is current, ms",$v,'unseen'); next }
      put($p,"$k until search is current, ms",$v,$e->{scan}{ms}+($e->{refresh}{spans}{'Indexer::run'}{to}//$e->{keyword_index}{ms}));
      put($p,"- $k: scan, ms",$v,$e->{scan}{ms}); }
    for my $q (['lookup','lookup'],['lookup_nothing','lookup that finds nothing'],['edges_tool','edges'],['near_small','neighbours, small file'],['near_large','neighbours, large file'],['related','related types of 12 hits'],['keyword','keyword search'],['meaning','search by meaning'],['all_gaps','(part) all gaps']) {
      my $found=$j->{questions}{$q->[0]}{found}; next if ref $found eq "HASH" && exists $found->{Err}; # Without the index nomon and wren cannot search by meaning
      put($p,"question: $q->[1], ms",$v,$j->{questions}{$q->[0]}{ms}) if $j->{questions} }
    my ($items,$rows)=(0,0); $rows+=$_->[1]//$_->[0] for values %{$j->{stored}{rows}}; $items+=($j->{stored}{rows}{$_}||[0])->[0]//0 for @code;
    put($p,'holds: code items',$v,$items); put($p,'holds: rows of all tables',$v,$rows);
    put($p,'saved file'.($what eq 'store'?' without vectors':'').', MB',$v,$j->{stored}{backup_mb});
  } elsif ($what eq 'stages') { for (qw(parse link store)) { put($p,"step: $_, ms",$v,$j->{$_}{ms}) if $mode eq 'time';
      if ($mode eq 'counts') { put($p,"peak live memory in $_, MB",$v,$j->{$_}{live_peak_mb}); put($p,"live memory after $_, MB",$v,$j->{$_}{live_mb}) } }
  } elsif ($what eq 'space') { my ($n,$c)=(0,0); $n+=$_->[1]//$_->[0] for values %{$j->{rows}}; $c+=($j->{rows}{$_}||[0])->[0]//0 for @code;
    put($p,'space: code items',$v,$c); put($p,'space: rows',$v,$n); put($p,'space: graph in memory, MB',$v,$j->{with_graph}-$j->{app_empty});
    put($p,'space: keyword index, MB',$v,$j->{with_keywords}-$j->{with_graph}); put($p,'space: graph in a file, MB',$v,$j->{graph_backup_mb});
    put($p,'space: peak live memory, parse to store, MB',$v,$j->{index_graph}{live_peak_mb}-$j->{app_empty});
    if ($j->{all_index_added}) { put($p,'space: all with vectors in memory, MB',$v,$j->{all_index_added}); put($p,'space: all with vectors in a file, MB',$v,$j->{all_backup_mb}); put($p,'space: items with a vector',$v,$j->{groups}{n}) }
    $bytes{$p}{$v}=$j->{tables}; $groups{$p}{$v}=$j->{groups} if $j->{groups}; $repeats{$p}{$v}=$j->{repeats} if $j->{repeats};
  } elsif ($what eq 'history') { for my $e (@{$j->{history}}) { my $n=$e->{edits}; next unless $n==0||$n==20||$n==200;
      if ($mode eq 'time') { put($p,"after $n edits: memory at rest, MB",$v,$e->{held}{rss_mb}); put($p,"after $n edits: the edit until search is current, ms",$v,$e->{update}{scan}{ms}+$e->{update}{refresh}{spans}{'Indexer::run'}{to}) if $n;
        put($p,"after $n edits: saved file, MB",$v,$e->{backup_mb}) }
      else { put($p,"after $n edits: live memory, MB",$v,$e->{held}{live_mb}) } } }
}}
sub med { my @x=@{$_[0]||[]}; return undef unless @x; return 'unseen' if grep{$_ eq 'unseen'}@x; @x=sort{$a<=>$b}@x; @x%2?$x[$#x/2]:($x[$#x/2]+$x[@x/2])/2 }
# How much more the versions of the last columns need than nomon or wren, whichever needs less. Not for a version that has no answer.
sub better { my $x=shift; my ($low)=sort{$a<=>$b}grep{defined&&$_ ne 'unseen'&&$_>0}map{med($x->{$_})}qw(nomon wren);
  map{my $m=med($x->{$_}); !defined $m||$m eq 'unseen'||!$low?'-':sprintf('%+.0f%%',100*($m/$low-1))}@W }
sub num { my $n=shift; return '-' unless defined $n; return $n if $n eq 'unseen'; abs($n)>=1000?do{my$t=sprintf('%.0f',$n);1 while $t=~s/^(-?\d+)(\d{3})/$1,$2/;$t}:abs($n)>=100?sprintf('%.0f',$n):abs($n)>=1?sprintf('%.1f',$n):sprintf('%.3f',$n) }
sub cell { my $x=shift; my $m=num(med($x)); return $m unless $ENV{SPREAD}&&@{$x||[]}>1&&$m ne 'unseen'; my @s=sort{$a<=>$b}@$x; "$m (".num($s[0])."-".num($s[-1]).")" }
my %mark=map{$_=>" *"}split " ",$ENV{MARK}||"";
my %plans=map{$_=>1}map{$_->[0]}@order; my @all=map{my $n=$_; grep{/^\Q$n\E(,|$)/}sort keys %plans}qw(semver petgraph syn tokio serde serde_core anstream toml_edit objc2-quartz-core ash ploke);
if ($ENV{SUMMARY}) { for my $m (["index until search ready, ms","index without vectors, ms"],["edit until search is current, ms"],["index: peak memory, MB"],["index: memory at rest, MB"],["space: graph in memory, MB"],["space: graph in a file, MB"],["space: code items"]) {
    print "\n**$m->[0]**\n\n| ".join(" | ","",@V,@to)." |\n|---".("|---"x(@V+@W))."|\n";
    for my $p (grep{$plans{$_}}@all) { my ($k)=grep{$d{$p}{$_}}@$m or next; my $x=$d{$p}{$k}; my @c=better($x); print "| `$p`",($k=~/^space/?"":$mark{$p}),($k=~/without/?" without vectors":"")," | ",join(" | ",(map{cell($x->{$_})}@V),@c)," |\n" } } exit }
for my $p (grep{$plans{$_}}@all) { print "\n### `$p`$mark{$p}\n\n| ".join(" | ","",@V,@to)." |\n|---".("|---"x(@V+@W))."|\n";
  for (grep{$_->[0] eq $p}@order) { my $k=$_->[1]; my $x=$d{$p}{$k}; my $cmp=join " | ",better($x);
    print "| $k | ",join(' | ',(map{cell($x->{$_})}@V),$cmp)," |\n" }
  if ((my $t=$bytes{$p}) && ($ENV{TOP}//8)) { my %all; for my $v (keys %$t) { $all{$_}{$v}=$t->{$v}{$_} for grep{$t->{$v}{$_}[1]=~/^-?\d+$/}keys %{$t->{$v}} }
    my $big=sub{ my @x=map{$all{$_[0]}{$_}?$all{$_[0]}{$_}[1]:0}grep{$t->{$_}}@V; my ($a,$b)=(sort{$a<=>$b}@x)[0,-1]; $b-$a };
    print "\nTables that differ most: rows, kB in memory, bytes for each row\n\n| ".join(" | ","",@V)." |\n|---".("|---"x@V)."|\n"; my $c=0;
    for my $k (sort{$big->($b)<=>$big->($a)||$a cmp $b}keys %all) { last if $c++>=($ENV{TOP}//8); print "| `$k` | ",join(' | ',map{my $x=$all{$k}{$_};$x?sprintf('%d, %.0f, %.0f',$x->[0],$x->[1]/1e3,$x->[1]/$x->[0]):'-'}@V)," |\n" } }
  for my $v (@V) { my $r=$repeats{$p}{$v}; print "\nMade text, $v: ",join('; ',map{my $c=$r->{$_};sprintf('%d %s, %d bytes, %d distinct with %d bytes (saves %.0f%%), largest group %d',$c->{n},$_,$c->{bytes},$c->{distinct},$c->{distinct_bytes},$c->{bytes}?100*(1-$c->{distinct_bytes}/$c->{bytes}):0,$c->{largest})}qw(calls items)),"; $r->{bytes_in_items} bytes belong to items, $r->{bytes_of_calls_without_items} to calls that made none; rows of texts in memory $r->{stored_bytes} bytes, with each text once $r->{stored_once_bytes}\n" if $r;
    my $g=$groups{$p}{$v}; print "\nItems with a vector, $v: $g->{n}, $g->{distinct} distinct texts, largest group $g->{largest}, in groups over 64: $g->{over_64}\n" if $g }
}
