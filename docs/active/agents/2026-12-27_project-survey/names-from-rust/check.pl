use strict; my $d="/tmp/claude-1000/s/148249410440/scratchpad/audit-names"; my $P="docs/active/agents/2026-12-27_project-survey";
my ($R,$C)=("$ENV{REF}/reference-1.101/src","$ENV{REF}/rust-1.101/compiler/rustc_resolve/src"); my $design=$ENV{DESIGN}||"/home/dev/ploke/$P";
my %ok=map{$_=>1}('same','implied','departs','open','missing','not ours','heading','helper'); my (%inv,%text,%seen,%count,$bad);
sub text{ my $f=shift; $text{$f}//=do{ local $/; my $t=''; if(open my $h,'<',$f){$t=<$h>} $t=~s/^\s*(?:\/\/[\/!]?|>)\s?//mg; $t=~s/\s+/ /g; $t } }
sub flat{ my $q=shift; $q=~s/^\s*(?:\/\/[\/!]?|>)\s?//; $q=~s/\s+/ /g; $q=~s/^ | $//g; $q }
sub bad{ $bad++; print "$_[0]\n" }
open my $i,'<',"$d/inventory.tsv"; while(<$i>){ chomp; my($k,$id,$at)=split /\t/; $at=~s/:\d+$//; $inv{$id}=[$k,$at] }
open my $t,'<',"$d/table.tsv" or die "no table.tsv\n"; my @rows;
while(<$t>){ chomp; next if /^id\t/; my @c=split /\t/,$_,-1; push @rows,\@c; my($id,$v,$q,$dq,$what,$prog)=@c;
 bad("line $.: ".@c." columns, not 6"),next if @c!=6; my $e=$inv{$id} or do{bad("not in the inventory: $id");next}; bad("twice: $id") if $seen{$id}++; bad("$id: verdict '$v'") unless $ok{$v}; $count{$e->[0]}{$v}++;
 my $f=($e->[0] eq 'R'?"$R/":"$C/").$e->[1]; if($v ne 'heading'){ bad("$id: no source quote") if length(flat($q))<8; bad("$id: source quote not in $e->[1]") if index(text($f),flat($q))<0 }
 if($v=~/^(same|implied|departs|open)$/){ if($dq=~/^([\w.\/-]+\.md): (.+)$/){ my($df,$x)=($1,$2); bad("$id: design quote not in $df") if index(text("$design/$df"),flat($x))<0 } elsif($v ne 'departs'){ bad("$id: '$v' without a design quote") } }
 bad("$id: nothing said") if length($what)<15 && $v ne 'heading'; bad("$id: '$v' without a program") if $v=~/^(departs|missing)$/ && !$prog; if($prog){ bad("$id: no output for program $prog") unless grep{-s}("$d/programs/$prog.out","$d/programs/$prog/out") } }
bad("no line for: $_") for grep{!$seen{$_}} sort keys %inv;
for my $k ('R','F'){ print "$k: ", join(', ',map{"$_ $count{$k}{$_}"} sort keys %{$count{$k}}), "\n" } print "problems: ",$bad||0,"\n";
