# where.pl <regex of the change>: a few places with the code of their function
use strict; my $R=shift; my $max=shift//8; my %n; my @l=grep{/$R/}<STDIN>; my %seen;
for(@l){ my($p,$o,$t,$at,$rest)=/^(\S+) (\S+) (\S+) (\d+,\d+): (.*)/ or next; next if $seen{$p}++; last if $max--<=0; my($a,$b)=split /,/,$at;
 open my $h,"-|","gzip -dc $ENV{HOME}/packages/after/$p.rows.gz"; my($sec,@own,$mod,%file,$name,$now);
 while(<$h>){ chomp; if(/^\@(\w+)/){$sec=$1;next} my @c=split /\t/; if(($sec eq "function"||$sec eq "method")&&$c[0] eq $o){ ($name)=$sec eq "method"?$c[2]:$c[1]; ($now)=grep{/^\[\d+,\d+\]$/}@c } if($sec eq "body"&&$c[0] eq $o){ for my $g ($c[4]=~/(\["\w+","\w+","[^"]*","[^"]*",\[[^"]*?\[$at\][^"]*?\])/g){ $rest.="\n      $g" } } }
 my($s,$e)=$now=~/(\d+),(\d+)/; my $txt=""; my ($dir)=glob "$ENV{HOME}/.cargo/registry/src/*/$p"; $name=~s/"//g;
 for my $f (split /\n/,`find $dir -name '*.rs' -size -900k`){ open my $g,"<",$f; local $/; my $x=<$g>; next if length($x)<$e; my $y=substr($x,$s,$e-$s); if($y=~/fn\s+\Q$name\E\b/){ my $w=substr($y,0,$b); if($w=~/\w+$/){ $txt=$f."\n".substr($y,0,$b)."<<<".substr($y,$b,60); last if substr($y,$a,$b-$a)=~/^\w+$/ } } }
 $txt=~s/.*\K(.{700})$/$1/s; print "### $p $name $at: $rest\n".substr($txt,-900)."\n"; }
