while(<>){
if(/^(\S+) (\S+) (t\d) parse(?:\+merge)? (\S+)(?: merge (\S+))? types (\S+) drop (\S+) all (\S+)\s+VmHWM:\s+(\d+)/){push @{$r{"$1 $3 $2"}},[$4,$5//0,$6,$7,$8,$9/1024]}
elsif(/^(\S+) ra .*?Total: ([\d.]+)(ms|s), (\d+)mb/){push @{$r{"$1 t1 ra"}},[0,0,0,0,$2*($3 eq "s"?1000:1),$4]} else {$bad++}}
for $k(sort keys %r){@o=();for $i(0..5){@v=sort{$a<=>$b}map{$_->[$i]}@{$r{$k}};push @o,sprintf "%8.1f",$v[$#v/2]} @v=sort{$a<=>$b}map{$_->[4]}@{$r{$k}}; print "$k n=".@v." @o  range $v[0]-$v[-1]\n"} print "bad ",$bad//0,"\n";
