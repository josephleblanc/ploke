for f in "$@"; do
awk '/^crate  /{p=1} p&&/^$/{exit} p' tmp_run/$f-types.txt | awk -v f=$f 'NR>1{s+=$3;p+=$4;u+=$5;w+=$(NF-2)} END{print f,"types same",s,"partly",p,"unknown",u,"wrong",w}'
echo "faults in types: $(grep -cP '\tfault\t' tmp_run/$f-types.txt)"; grep "contradict" tmp_run/$f-types.txt
awk -v f=$f '/ same [0-9]+, in a list/{for(i=1;i<=NF;i++){v=$(i+1);gsub(",","",v);if($i=="same")s+=v;if($i=="list")l+=v;if($i=="wrong")w+=v;if($i=="unseen")u+=v;if($i=="unknown")k+=v}} END{print f,"bodies same",s,"list",l,"wrong",w,"unseen",u,"unknown",k}' tmp_run/$f-bodies.txt
awk '/^types of expressions/{print;getline;print} /fault in types|type from later/{print} /^`x.name/{print; p=1} p&&/  known$/{print; p=0} /one of a list$/{print} /^  One /&&!o{print;o=1}' tmp_run/$f-calls.txt; done
