# facts.pl <cases output>... : judges what `cases` printed. One column per file. The right answers are written here by hand.
# Lines: number, lane, fact, then for each file `right`, `wrong` or `refused` (the whole package is refused with an error).
# NOTES=1 adds why something is not right.
use strict; use warnings; no warnings 'uninitialized'; use JSON::PP;
my $J=JSON::PP->new->allow_nonref->canonical; sub js { $J->encode($_[0]) }

# ---- reading ----
sub load { my %o; open my $f,'<',$_[0] or die "$_[0]: $!";
  while(<$f>){ next unless /^@@/; chomp; my($c,$k,$t)=split /\t/,substr($_,2),3; my $e=$o{$c}//={T=>{},text=>''};
    if($k=~/^T:(.*)/){ my $n=$1; my $j=$J->decode($t); my @h=@{$j->{headers}}; $e->{T}{$n}=[map{my %h;@h{@h}=@$_;\%h}@{$j->{rows}}]; $e->{text}.="$k $t\n" if $n!~/_type$|^(function|method|trait|const|static|macro|module|file_mod)$/ }
    elsif($k=~/^(UNRES|UNRES_IMPORT|CTX)$/){ push @{$e->{$k}},$t }
    else { $e->{$k}=$t; $e->{text}.="$k $t\n" if $k eq 'CHANGE' } } \%o }
our $c; # the case at hand
sub tbl { @{$c->{T}{$_[0]}||[]} }
sub ref1 { my($t,$n)=@_; my @r=grep{$_->{name} eq $n}tbl($t); $r[0] }
sub named { my $n=$_[0]; my $m=$c->{named}//=do{ my %n; for my $t(qw(function method struct enum union trait type_alias const static macro module impl import assoc_type assoc_const generic_type generic_const generic_lifetime field variant)){ $n{$_->{id}}="$t ".($_->{name}//'') for tbl($t) } \%n }; $m->{$n}//"? $n" }
sub parent { my $m=$c->{parent}//=do{ my %p; for(tbl('syntax_edge')){ $p{$_->{target_id}}//=$_->{source_id} if $_->{relation_kind}=~/^Contains$/ } \%p }; $m->{$_[0]} }
sub place { my $m=parent($_[0]) or return ''; my($r)=grep{$_->{id} eq $m}tbl('module'); join '::',@{$r->{path}||[]} }
sub file { my $m=$_[0]; for(0..9){ my($r)=grep{$_->{owner_id} eq $m}tbl('file_mod'); return $r->{file_path} if $r; $m=parent($m) or return '' } '' }
sub index_types { my %i; for my $t(grep{/_type$/ && !/^(assoc|generic)_/}keys %{$c->{T}}){ $i{ty}{$_->{type_id}}=[$t,$_] for tbl($t) }
  push @{$i{kids}{$_->{parent_type_id}}},$_ for tbl('type_contains'); for my $t(qw(type_argument type_part)){ push @{$i{parts}{$_->{type_id}}},$_ for tbl($t) }
  push @{$i{rel}{$_->{source_id}}},$_->{target_id} for tbl('type_relation'); \%i }
sub types { $c->{types}//=index_types() }
sub links { @{types()->{rel}{$_[0]}||[]} }              # items that a type leads to
sub lnk { join '|',sort map{named($_)}links($_[0]) }
sub kids { @{types()->{kids}{$_[0]}||[]} }
sub ty { my($id,$d)=@_; $d//=0; return '..' if $d>7; my $i=types(); my $e=$i->{ty}{$id} or return 'MISSING'; my($t,$r)=@$e; my %r=%$r; $t=~s/_type$//;
  my @f; for(sort keys %r){ next if $_ eq 'type_id' || !defined $r{$_}; my $j=js($r{$_}); next if $j eq 'false'||$j=~/[0-9a-f]{8}-[0-9a-f]{4}-/; push @f,"$_=$j" }
  my $pos=sub{ my $x=$_[0]{place}//$_[0]{position}; ref $x?join('.',map{sprintf'%02d',$_}@$x):sprintf('%03d',$x) };
  my @x; for(@{$i->{parts}{$id}||[]}){ my %q=%$_; my $p=$pos->($_); delete @q{qw(type_id place position)}; push @x,[$p,'#'.join(',',map{"$_=".js($q{$_})}grep{defined $q{$_}}sort keys %q)] }
  for(@{$i->{kids}{$id}||[]}){ push @x,[$pos->($_),"$_->{kind}".($_->{is_tilde_const}?"/~const":'').($_->{polarity} && $_->{polarity} ne 'Positive'?"/$_->{polarity}":'').(@{$_->{for_lifetimes}||[]}?'/for'.js($_->{for_lifetimes}):'').':'.ty($_->{child_type_id},$d+1)] }
  my $s=$t.'('.join(',',@f).')'; $s.='{'.join('; ',map{$_->[1]}sort{$a->[0] cmp $b->[0]||$a->[1] cmp $b->[1]}@x).'}' if @x; my $l=lnk($id); $s.="->$l" if $l; $s }
sub param { my @r=grep{$_->{name} eq $_[0]}tbl('param'); $r[0]{type_id} } # type of a parameter with this name
sub alias { my $r=ref1('type_alias',$_[0]); $r->{ty_id} }
sub uses { my($owner,$role)=@_; my @r=grep{$_->{role} eq $role && ($owner eq '*'||named($_->{owner_id}) eq $owner)}tbl('type_use'); @r }
sub use_text { join ' ;; ',map{ my $u=$_; ($u->{is_tilde_const}?'~const ':'').($u->{polarity} && $u->{polarity} ne 'Positive'?"$u->{polarity} ":'').(@{$u->{for_lifetimes}||[]}?'for'.js($u->{for_lifetimes}).' ':'').ty($u->{root_type_id}).join('',map{my $t=$_; map{" binder=".js($_->{binder})}grep{$_->{type_use_id} eq $u->{id} && @{$_->{binder}||[]}}tbl($t)}grep{/slot$/}keys %{$c->{T}}) }@_ }
sub into { my $n=shift; my($i)=grep{$_->{name} eq $n}tbl('import'); return undef unless $i; my %l; for(tbl('syntax_edge')){ next unless $_->{relation_kind} eq 'ImportedBy'; $l{named($_->{source_id})}=1 if $_->{target_id} eq $i->{id}; $l{named($_->{target_id})}=1 if $_->{source_id} eq $i->{id} } join '|',sort keys %l }
sub attrs { my($re)=@_; join '|',sort map{named($_->{owner_id})}grep{js($_)=~$re}tbl('attribute') }
sub docs { my($t,$n)=@_; my($r)=grep{$n eq ''||$_->{name} eq $n}tbl($t); $r->{docstring}//'' }
sub method_param { my($m,$of)=@_; # root types of the parameters of a method in an impl (or trait)
  my @m=grep{$_->{name} eq $m}tbl('method'); my %impl=map{$_->{id}=>1}tbl('impl'); @m=grep{!!$impl{$_->{owner_id}} == ($of eq 'impl')}@m; my %m=map{$_->{id}=>1}@m; map{$_->{root_type_id}}grep{$m{$_->{owner_id}} && $_->{role} eq 'MethodParam'}tbl('type_use') }
sub inside { my($id,$path)=@_; my @todo=($id); my(%s,@f); while(@todo){ my $t=shift @todo; next if $s{$t}++; my $e=types()->{ty}{$t}; push @f,$t if $e && join('::',@{$e->[1]{path}||[]}) eq $path; push @todo,map{$_->{child_type_id}}kids($t) } @f } # types with this path below a type
sub cause { my $p=js([split /::/,$_[0]]); $p=~s/,/, /g; my @u=grep{index($_,"path: $p")>=0}@{$c->{UNRES}||[]}; $u[0]=~/cause: (\w+)/; $1//'' }
sub words { my($t,$n,%w)=@_; my $r=ref1($t,$n) or return "no $t $n"; for(qw(is_const is_async is_unsafe is_extern)){ return "$n: no column $_" unless exists $r->{$_}; my $v=$r->{$_}?1:0; return "$n: $_ is $v" if $v != ($w{$_}?1:0) } return "$n: abi ".js($r->{abi}) if ($r->{abi}//'') ne ($w{abi}//''); '' }
sub all_of { my @bad=grep{$_ ne ''}@_; @bad?$bad[0]:'' }
sub has { my($text,$re,$what)=@_; $text=~$re?'':"$what: ".substr($text,0,230) }
sub eqs { my($a,$b,$what)=@_; ($a//'none') eq $b?'':"$what is `".($a//'none')."`, not `$b`" }

# ---- facts: lane, words, case, check (returns '' or what is wrong), editions, whether an error of the parser is the right answer ----
our @F; sub fact { my($lane,$text,$case,$check,%o)=@_; push @F,{lane=>$lane,text=>$text,case=>$case,check=>$check,%o} }
my @differ=([qw(fn_two fn_ret)],[qw(a3 a4)],[qw(la lb)],[qw(dyn_b dyn_maybe)],[qw(dyn_b dyn_c)],[qw(dyn_b dyn_b_plus)],[qw(item_eq item_arg)],[qw(item_eq item_eq_y)],[qw(dxy dyx)],[qw(fn_one fn_var)],[qw(p_global p_local)],[qw(mac_paren mac_other)],[qw(df_ret df_two)],[qw(df_ret df_one)],[qw(df_two df_one)],[qw(fn_two fn_unsafe)],[qw(fn_two fn_extern)],[qw(vec vec_x)],[qw(r_a r_b)],[qw(r_a r_static)],[qw(r_a r_mut)],[qw(r_a r_none)],[qw(ptr_c ptr_m)],[qw(arr4 arr5)],[qw(tup1 plain)],[qw(q1 q2)],[qw(q1 q1y)],[qw(for_fn not_for)],[qw(ib ii)],[qw(ifr ift)],[qw(ip inp)],[qw(inp im)]);
my @same=map{[$_,"${_}_again"]}qw(fn_two a3 la dyn_b dxy mac_paren vec r_a arr4 q1);
sub pairs { my($want,@p)=@_; my @bad; for(@p){ my($x,$y)=map{param($_)}@$_; push @bad,"@$_" if !$x||!$y||($x ne $y xor $want) } @bad?@bad." pairs: ".join(', ',@bad):'' }
fact types=>'32 pairs of different types in one item have different IDs','q01',sub{pairs(1,@differ)};
fact types=>'10 pairs of equal types in one item have one ID','q01',sub{pairs(0,@same)};
fact types=>'`T: ?Sized` and `T: Sized` can be told apart','q01',sub{ my %u; for my $n(qw(TM TS)){ $u{$n}=join ' ',map{"$_->{root_type_id} $_->{polarity}"}uses("generic_type $n",'GenericParamBound') } $u{TM} && $u{TS} && $u{TM} ne $u{TS}?'':'same type' };
fact types=>'`U` of two associated types of one trait: two types, each linked to its own `U`','p01',sub{ my %t; for my $u(uses('*','AssociatedTypeBound')){ $t{$_}=join '|',links($_) for inside($u->{root_type_id},'U') } my %l=map{$_=>1}grep{$_}values %t; keys %t==2&&keys %l==2?'':(keys %t).' types, '.(keys %l).' linked' };
fact types=>'`for<\'a>` is kept: function pointer, `dyn`, bound, `where`','p02',sub{ all_of(has(ty(alias('FnFor')),qr/aaa.*reference/,'fn'),has(ty(alias('DynFor')),qr/(binder|for)\S*bbb.*reference|for\["bbb"\]/,'dyn'),has(use_text(uses('function bound_for','GenericBound')),qr/(for|binder)\S*ccc/,'bound'),has(use_text(uses('function where_for','WherePredicateSubject')),qr/(for|binder)\S*ddd/,'where'),has(use_text(uses('function where_for_in','WherePredicateBound')),qr/(for|binder)\S*eee/,'where in')) };
fact types=>'`dyn Tr + \'a` and `impl Tr + \'a` keep the lifetime','p02',sub{ all_of(has(ty(alias('DynPlus')),qr/fff/,'dyn'),has(ty(ref1('function','impl_plus')->{return_type_id}),qr/ggg/,'impl')) };
fact types=>'`T: \'a`, `where \'a: \'b`, `trait X: \'a`, `type A: \'a` are stored','p02',sub{ my $t=js([tbl('lifetime_bound')]).js([tbl('lifetime_predicate')]); my $n=()=$t=~/"nnn"/g; all_of(has($t,qr/"hhh"/,'where T'),has($t,qr/"iii"/,'inline T'),has($t,qr/"kkk"/,'where life'),$n>=2?'':"trait and type: $n") };
fact types=>'Array lengths `4usize`, `N`, `1 + 2` are kept','p02',sub{ all_of(has(ty(alias('Arr4u')),qr/"4 ?usize"/,'4usize'),has(ty(param('arr_param')),qr/length="N"/,'N'),has(ty(alias('ArrSum')),qr/1 ?\+ ?2/,'1 + 2')) };
fact types=>'Names in `fn(first: u8, second: u16)` are kept','p02',sub{ has(ty(alias('FnNamed')),qr/first_nm.*second_nm/,'names') };
fact types=>'`impl Tr + use<\'a, T>` keeps what it captures; `use<>` is not nothing','p02use',sub{ my %r=map{$_=>ty(ref1('function',$_)->{return_type_id})}qw(uses uses_none plain); all_of(has($r{uses},qr/uuu.*"T"/,'uses'),$r{uses_none} ne $r{plain}?'':'use<> as without') },editions=>[2018,2021];
fact types=>'`impl Tr + use<..>` in edition 2015','p02use',sub{ has(ty(ref1('function','uses')->{return_type_id}),qr/uuu/,'uses') },editions=>[2015];
fact types=>'`T: ~const Tr` is stored and differs from `T: Tr` (refused on purpose since `cbe14efdf`, as the stable rustc does)','p02const',sub{ my($t,$p)=map{use_text(uses("function $_",'GenericBound'))}qw(tilde plain); $t eq ''?'no bound':$t eq $p?'same as without':'' },editions=>[2018,2021];
fact types=>'In `<S as Tr<A>>::X`, `A` is an argument of the trait only','p12qself',sub{ my $t=ty(alias('Proj')); my $n=()=$t=~/Argument:\w+\(path=\["A"\]\)/g; $n==1?'':"$n times: $t" };
fact types=>'Types of files that no target reaches are not stored','p08',sub{ my $t=join ' ',map{js($_)}tbl('named_type'),tbl('trait_ref_type'),tbl('trait_bound_type'); $t=~/Orphan/?'stored':$t=~/UsedOnly/?'':'UsedOnly is missing' };
fact types=>'Generic parameters of methods, traits, aliases, associated types; defaults of consts','p04ok',sub{ my %n=map{$_->{name}=>1}tbl('generic_type'),tbl('generic_const'),tbl('generic_lifetime'); my @m=grep{!$n{$_}}qw(TS TI TM lm CM TT lt CT TA la TX TL ll CD CB TDEF TE TU TF); my $d=js(ref1('generic_const','CD')->{default}); @m?"missing @m":$d=~/5/?'':"default of CD is $d" };

fact items=>'`unsafe`, `const`, `extern "C"` of functions','p05',sub{ all_of(words('function','plain_fn'),words('function','unsafe_fn',is_unsafe=>1),words('function','const_fn',is_const=>1),words('function','extern_fn',is_extern=>1,abi=>'C'),words('function','extern_bare_fn',is_extern=>1),words('function','both_fn',is_unsafe=>1,is_extern=>1,abi=>'system')) };
fact items=>'`unsafe`, `const`, `extern "C"` of methods','p05',sub{ all_of(words('method','plain_m'),words('method','unsafe_m',is_unsafe=>1),words('method','const_m',is_const=>1),words('method','extern_m',is_extern=>1,abi=>'C'),words('method','unsafe_t',is_unsafe=>1),words('method','plain_t')) };
fact items=>'`async` of functions and methods','p05async',sub{ all_of(words('function','async_fn',is_async=>1),words('function','async_unsafe_fn',is_async=>1,is_unsafe=>1),words('method','async_m',is_async=>1),words('method','async_t',is_async=>1)) };
fact items=>'`unsafe impl`, `unsafe trait`','p05',sub{ my @u=grep{$_->{is_unsafe}}tbl('impl'); my $t=ref1('trait','UnsafeTr'); @u==2&&$t->{is_unsafe}&&!ref1('trait','Tr')->{is_unsafe}?'':@u.' unsafe impls, trait '.js($t->{is_unsafe}) };
fact items=>'`auto trait`','p05auto',sub{ ref1('trait','AutoTr')->{is_auto}&&!ref1('trait','PlainTr')->{is_auto}?'':'not told' };
fact items=>'`impl !Tr for X` is told apart','p05neg',sub{ my @n=grep{$_->{is_negative}}tbl('impl'); @n==1?'':@n.' of 1' };
fact items=>'A method without a body in an `impl` is stored','p07body',sub{ ref1('method','nobody')?'':'missing' };
for(['p07alias','`trait A = B;`',qr/AliasTr/],['p07const','`const X: u8;` in an `impl`',qr/NOVALUE/],['p07static','`static X: u8;`',qr/NOVALUE/],['p07freefn','`fn f();`',qr/free_nobody/],['p07macro2','`macro m($x:expr) {..}`',qr/mac_two/]){ my($k,$w,$re)=@$_; fact items=>"$w, which is not stored, is told",$k,sub{ $c->{text}=~$re||grep({js($_)=~$re}map{tbl($_)}qw(trait const static function macro))?'':'silent' } }
fact items=>'Docs of fields and variants','p03',sub{ all_of(has(docs('field','fld'),qr/DOC_FIELD/,'field'),has(docs('field','un_a'),qr/DOC_UNION_FIELD/,'union'),has(docs('field','vf'),qr/DOC_VARIANT_FIELD/,'variant field'),has(docs('variant','V'),qr/DOC_VARIANT\b/,'variant')) };
fact items=>'Docs of impls, methods, associated consts and types','p03',sub{ all_of(has(docs('impl',''),qr/DOC_IMPL/,'impl'),has(docs('method','meth'),qr/DOC_METHOD/,'method'),has(docs('assoc_const','AC'),qr/DOC_ASSOC_CONST/,'const'),has(docs('assoc_type','At'),qr/DOC_ASSOC_TYPE/,'type')) };
fact items=>'Docs of `use` and `extern crate`','p03',sub{ my $t=join ' ',map{$_->{docstring}//''}tbl('import'); all_of(has($t,qr/DOC_IMPORT/,'use'),has($t,qr/DOC_EXTERN_CRATE/,'extern crate')) };
fact items=>'Attributes of fields and variants','p03',sub{ all_of(eqs(attrs(qr/mark_field\b/),'field fld','field'),eqs(attrs(qr/mark_variant\b/),'variant V','variant')) };
fact items=>'Attributes of impls and methods','p03',sub{ all_of(has(attrs(qr/mark_impl\b/),qr/^impl/,'impl'),eqs(attrs(qr/mark_method\b/),'method meth','method')) };
fact items=>'Attributes of `use` and `extern crate`','p03',sub{ all_of(has(attrs(qr/mark_import\b/),qr/^import/,'use'),has(attrs(qr/mark_extern_crate\b/),qr/^import/,'extern crate')) };
fact items=>'Attributes of parameters and generic parameters','p03',sub{ all_of(has(attrs(qr/mark_param\b/),qr/./,'parameter'),has(attrs(qr/mark_generic\b/),qr/./,'generic')) };
fact items=>'Attribute macros on functions, impls, methods, structs, traits, modules','p17attr',sub{ my $t=attrs(qr/some_rt/); my $n=()=$t=~/\w+ /g; all_of(map{has($t,$_,$_)}qr/function attr_fn/,qr/impl/,qr/method attr_m/,qr/struct Q/,qr/trait Tq/,qr/module mq/) };
fact items=>'Parameters of methods have rows with name, place and `self`','p04ok',sub{ my %p=map{($_->{name}//'')=>$_}tbl('param'); all_of(defined $p{first_mp}?eqs($p{first_mp}{param_index},1,'first_mp'):'first_mp is missing',defined $p{trait_mp}?eqs($p{trait_mp}{param_index},1,'trait_mp'):'trait_mp is missing',(grep{$_->{is_self}}tbl('param'))==2?'':'self is not told') };
fact items=>'`self: Box<Self>` is a receiver','p06recv',sub{ my %m=map{$_->{id}=>$_->{name}}tbl('method'); my %s; $s{$m{$_->{function_id}//$_->{owner_id}}}++ for grep{$_->{is_self}}tbl('param'); my @m=grep{!$s{$_}}qw(by_box by_ref by_rc short short_mut val dflt); @m?"no receiver row: @m":$s{none}?'none has one':'' };
fact items=>'`unsafe extern "C" { safe fn .. }` is read, `safe` is told from `unsafe`','p06ext',sub{ my($s,$u)=map{ref1('function',$_)}qw(safe_f unsafe_f); !$s||!$u?'missing':!exists $s->{is_unsafe}?'no column':!$s->{is_unsafe}&&$u->{is_unsafe}?'':'wrong word' };
fact items=>'Visibility of `extern crate`','p17vis',sub{ my %v=map{$_->{name}=>$_->{vis_kind}}tbl('import'); all_of(eqs($v{pub_core},'public','pub'),eqs($v{priv_std},'inherited','private'),eqs($v{crate_alloc},'crate','pub(crate)')) };
fact items=>'A macro call in an `extern` block has the conditions of the block','p09',sub{ my $t=$c->{macro_calls}.js([map{+{%$_,cfgs=>$_->{cfgs}}}tbl('macro_call')]); $t=~/unix/?'':'no conditions' };

fact links=>'`use crate::name` finds a `#[macro_export]` macro','p10',sub{ eqs(into('from_root'),'macro exported','link') };
fact links=>'A `#[macro_export]` macro is not found at `crate::module::name`','p10',sub{ eqs(into('from_module'),'','link') };
fact links=>'Exported macros with the paths of edition 2015: at the root only','p10b',sub{ all_of(eqs(into('from_root'),'macro exported','root'),eqs(into('from_module'),'','module')) };
my @self=(sub{ all_of(eqs(into('b'),'module b','{self}'),eqs(into('cc'),'module b','{self as cc}'),eqs(into('en'),'enum En','enum'),eqs(into('tt'),'trait Tt','trait'),eqs(into('st'),'','struct'),eqs(into('ff'),'','function'),eqs(into('kk'),'','const'),eqs(into('both'),'function b|module b','use b')) });
fact links=>'`use a::b::{self}` takes a module, enum or trait, nothing else','p11',$self[0]; fact links=>'`use a::b::{self}` with the paths of edition 2015','p11b',$self[0];
fact links=>'`use super::*` takes no macro without `#[macro_export]`, and an exported one from the root only','t17globmacro',sub{ my $of=sub{ my $m=$_[0]; my(@i)=grep{place($_->{id}) eq $m}tbl('import'); my %l; for my $i(@i){ for(tbl('syntax_edge')){ next unless $_->{relation_kind} eq 'ImportedBy'; my $o=$_->{target_id} eq $i->{id}?$_->{source_id}:$_->{source_id} eq $i->{id}?$_->{target_id}:next; my $n=named($o); $l{$n}=1 if $n=~/^macro / } } join '|',sort keys %l }; all_of(eqs($of->('crate::a::below'),'','super::*'),eqs($of->('crate::top'),'macro shown','crate::*')) };
fact links=>'`use std::fmt::{self as format}` has the path `std::fmt`','p11',sub{ my $r=ref1('import','format'); eqs(join('::',@{$r->{source_path}||[]}),'std::fmt','path') };
fact links=>'`T::Out` of a parameter `T` is not taken for the module `T`','p12tout',sub{ all_of(has(lnk(param('sh')),qr{^(assoc_type Out)?$},'T::Out'),eqs(lnk(param('di')),'struct Out','without parameter')) };
fact links=>'`Box<Tr>` without `dyn` leads to the trait','p12box',sub{ all_of(map{ my($p,$n,$t)=@$_; my @l=map{lnk($_)}inside(param($p),$n); has(join(' ',@l),qr/^trait $t$/,$p) }['ba','Tr','Tr'],['bp','sub::Deep','Deep'],['br','Tr','Tr']) };
fact links=>'`Self` in `impl<D> Dims for D` is the parameter, not `enum D`','p12self',sub{ my @l=map{lnk($_)}method_param('dims','impl'); my @o=map{lnk($_)}method_param('d2','impl'); all_of(eqs("@l",'generic_type D','parameter'),eqs("@o",'enum D','enum')) };
fact links=>'`Self` in `impl<T> Tr for T`','t01self',sub{ eqs(join(' ',map{lnk($_)}method_param('conv','impl')),'generic_type T','link') };
fact links=>'`Self` in a field of its own type','t01self',sub{ my $r=ref1('field','next'); eqs(join(' ',map{lnk($_)}inside($r->{type_id},'Self')),'struct Node','link') };
fact links=>'`::shapes::Lit` in edition 2015','p12glob',sub{ eqs(join(' ',map{lnk($_->{root_type_id})}grep{named($_->{owner_id}) eq 'function glob_f'}uses('*','GenericBound')),'trait Lit','link') };
fact links=>'`::shapes::Lit` through `extern crate self as shapes`','p12selfcrate',sub{ eqs(join(' ',map{lnk($_->{root_type_id})}uses('function self_f','GenericBound')),'trait Lit','link') };
fact links=>'An own `struct f16` wins over the primitive','t02prim',sub{ all_of(eqs(lnk(param('root_p')),'struct f16','same module'),eqs(lnk(param('own_p')),'struct f16','imported'),eqs(cause('f32'),'Builtin','f32')) };
fact links=>'`where K: ..` on a method reaches the parameter of the impl','t03where',sub{ my @u=grep{named($_->{owner_id})=~/^(method get|generic_type K)$/}uses('*','WherePredicateSubject'),uses('*','WhereGenericParamBound'); my $k=grep{lnk($_->{root_type_id}) eq 'generic_type K'}@u; my $b=grep{$_->{role} eq 'WhereGenericParamBound' && named($_->{owner_id}) eq 'generic_type K'}@u; $k&&$b?'':"subject $k, bound at the parameter $b" };
fact links=>'A parameter of a generic associated type, in its bound and in an impl','t04gat',sub{ my $to=sub{ my $n=$_[0]; join ' ',map{lnk($_->{type_id})}grep{join('::',@{$_->{path}}) eq $n}tbl('named_type') }; all_of(eqs($to->('G'),'generic_type G','bound'),eqs($to->('GI'),'generic_type GI','impl')) };
fact links=>'The cause for `N` in `A<N>` names the const parameter','p12n',sub{ all_of(eqs(cause('N'),'ConstParam','N'),eqs(cause('Nowhere'),'NotFound','Nowhere')) };
fact links=>'`impl !Tr for X` is not found as an impl of `Tr`','p05neg',sub{ my @h=grep{/"Mine".*ImplOfTrait/}@{$c->{CTX}}; @h==1&&$h[0]=~/Pos/?'':@h.' impls found' };
fact related=>'Two items with one key are an error that names them','t16twokeys',sub{ $c->{TWO}=~/^ERROR.*(second|impostor)/s?'':substr($c->{TWO},0,150) };

fact review=>'What an own macro makes is stored, with links','t11made',sub{ my $f=ref1('field','glow') or return 'no field'; all_of(ref1('struct','Desk')?'':'no struct',ref1('method','shine')?'':'no method',eqs(lnk($f->{type_id}),'struct Bulb','link')) };
fact review=>'A call that no rule fits is told, the items around it stay','t12nofit',sub{ my @m=grep{!ref1('struct',$_)}qw(Fine Good After); @m?"missing @m":grep({js($_)=~/"two"/&&js($_)=~/Gap/}tbl('macro_call'))||tbl('macro_gap')?'':'silent' };
fact review=>'A macro of a dependency, called by path or under another name','t05usesame',sub{ my @m=grep{!ref1('struct',$_)}qw(ByPath ByName); @m?"missing @m":'' };
fact review=>'A macro of a dependency with the name of its crate, `use lamp::lamp;`','t05usesame',sub{ ref1('struct','ByUse')?'':'missing' };
fact review=>'`$crate` of a dependency is not this package','t06dollardep',sub{ ref1('struct','Desk') or return 'Desk is missing'; my @t=map{$_->{type_id}}grep{named($_->{owner_id}) eq 'struct Desk'}tbl('field'); my @i=map{$_->{trait_type}}grep{$_->{trait_type}}tbl('impl'); my @l=grep{$_}map{lnk($_)}@t,@i; @l?"linked to own: @l":'' };
fact review=>'`$crate` in tests is the library','t07dollartest',sub{ my $s=ref1('struct','InTest') or return 'InTest is missing'; my @f=map{links($_->{type_id})}grep{$_->{owner_id} eq $s->{id}}tbl('field'); return @f." of 2 linked" if @f!=2; my @w=grep{file($_)!~m{src/lib.rs}}@f; @w?'linked to the test: '.join(' ',map{named($_)}@w):'' };
fact review=>'A file mounted twice: written items at both places','t08twice',sub{ my %p=map{place($_->{id})=>1}grep{$_->{name} eq 'Written'}tbl('struct'); $p{'crate::left'}&&$p{'crate::right'}?'':'only '.join(' ',sort keys %p) };
fact review=>'A file mounted twice: made items, each by the macro of its place','t08twice',sub{ my($e,$s)=(ref1('enum','Sided'),ref1('struct','Sided')); $e&&$s?'':'enum '.($e?'yes':'no').', struct '.($s?'yes':'no') };
fact review=>'A file shared by library and program, made items of both','t09shared',sub{ my($e,$s)=(ref1('enum','Shared'),ref1('union','Shared')); $e&&$s?'':'library '.($e?'yes':'no').', program '.($s?'yes':'no') };
fact review=>'`[patch.crates-io]` is followed','t10patch',sub{ ref1('struct','Unpatched')?'items of the unpatched package':ref1('struct','Patched')||tbl('macro_gap')?'':'silent' };
fact review=>'`[patch.crates-io]` without a lock file: the version is said to be a guess, or the call is a gap','t18nolock',sub{ return '' if ref1('struct','Patched')||tbl('macro_gap'); my @o=map{js($_->{outcome})}grep{$_->{macro_package}}tbl('macro_call'); (@o && !(grep{!/Guess/}@o)) ? '' : 'not told' };
fact next=>'A macro in the place of a type','t13type',sub{ my @t=map{$_->{self_type}}grep{$_->{trait_type}}tbl('impl'); all_of(has(lnk($t[0]).' '.ty($t[0]),qr/struct Bulb/,'impl'),has(ty(param('made_p')),qr/struct Bulb/,'parameter')) };
fact review=>'`std::thread_local!`: items, or told as a gap','t15thread',sub{ ref1('const','LIT')||ref1('static','LIT')||grep({js($_)=~/std/}tbl('macro_gap'))?'':'silent' };
fact derives=>'`#[derive(Clone, PartialEq)]` makes impls','t14derive',sub{ my @i=grep{$_->{trait_type}}tbl('impl'); my $t=join ' ',map{ty($_->{trait_type})}@i; $t=~/Clone/&&$t=~/PartialEq/?'':@i.' impls' };

fact buildrs=>'`[lib] edition` counts','p17edition',sub{ ref1('function','async')?'':'missing' };
fact buildrs=>'A `[lib] path` that does not exist: the error names the file','p14nolib',sub{ has($c->{PARSE_ERR},qr/not_there/,'error') },error=>1;
fact buildrs=>'A `Cargo.toml` that cannot be read: an error with the reason','p14type',sub{ has($c->{PARSE_ERR},qr/TOML parse error/,'error') },error=>1;
fact buildrs=>'An unknown `$TARGET`: one error, not one for each file','p14targetmany+bogus',sub{ my $n=()=$c->{PARSE_ERR}=~/bogus-unknown-thing/g; $n==1?'':"$n errors" },error=>1;

# ---- judging ----
my @files=@ARGV; my @D=map{load($_)}@files; my $k=0; my @right=(0)x@D;
for my $f(@F){ $k++; my(@out,@note); for my $d(0..$#D){ my @e=$f->{editions}?@{$f->{editions}}:grep{defined $D[$d]{"$f->{case}\@$_"}}2015,2018,2021; my(@bad,@ref);
    push @bad,'not run' unless @e; for my $e(@e){ local $c=$D[$d]{"$f->{case}\@$e"}; my $err=$c->{PARSE_ERR}||$c->{STORE_ERR}||$c->{PANIC}; my $w; if(!$c){$w='not run'} elsif($err && !$f->{error}){ push @ref,$e; $w="refused: ".substr($err,0,160) } else { $w=eval{$f->{check}->()}; $w="FAULT in facts.pl: $@" if $@ } push @bad,[$e,$w] if $w ne '' }
    my $o=!@bad?'right':@ref==@bad?'refused':'wrong'; $o.=' in '.join(', ',map{ref $_?$_->[0]:$_}@bad) if @bad && @bad<@e; $right[$d]++ if !@bad; push @out,$o; push @note,ref $bad[0]?"$bad[0][0]: $bad[0][1]":$bad[0] }
  print join("\t",$k,$f->{lane},$f->{text},@out),"\n"; if($ENV{NOTES}){ for(0..$#D){ (my $n=$note[$_])=~s/\s+/ /g; print "\t\t  $files[$_]: $n\n" if $n ne '' } } }
print join("\t",'','','right of '.@F,@right),"\n";
