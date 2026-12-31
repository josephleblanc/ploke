# rustc on into_iter in macros across editions
d=~/bin-drops/edi; mkdir -p $d; cd $d
cat > base.rs <<'X'
#[macro_export] macro_rules! each { ($b:expr) => { $b.into_iter() } }
#[macro_export] macro_rules! named { ($b:expr, $m:ident) => { $b.$m() } }
X
cat > top.rs <<'X'
fn name<T>(_: T) -> &'static str { std::any::type_name::<T>() }
fn main() { println!("{} {} {}", name(base::each!([1u16, 2, 3])), name(base::named!([1u16, 2, 3], into_iter)), name([1u16, 2, 3].into_iter())); }
X
for e in "2018 2021" "2021 2018"; do set -- $e
rustc -Awarnings --edition $1 --crate-type rlib --crate-name base base.rs && rustc -Awarnings --edition $2 --extern base=libbase.rlib top.rs && echo "base $1 top $2: $(./top)"; done
rustc --version
