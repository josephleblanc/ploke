D=~/clo; rm -rf $D; mkdir $D; awk -v d=$D 'BEGIN{n=1} /^\/\/---/{n++;next} {print > (d "/" sprintf("%02d",n) ".rs")}' tmp_run/d5.rs
rustc --version
for f in $D/*.rs; do rustc --edition 2024 --crate-type lib --emit metadata -A warnings -o $D/x.rmeta $f 2> $D/err; r=$?; echo "$(head -1 $f) => $([ $r = 0 ] && echo yes || echo "no $(grep -oE '^error\[E[0-9]+\]' $D/err | head -1)")"; done; rm -rf $D
mkdir -p ~/nv; cat > ~/nv/n.rs <<'X'
fn out<R, F: Fn() -> R>(_: &F) -> &'static str { std::any::type_name::<R>() }
fn main() { println!("closure that panics: {}", out(&|| panic!())); println!("if with two ends: {}", out(&|| if std::env::args().count() > 5 { panic!() } else { std::process::exit(0) })); println!("return: {}", out(&|| { let x = if std::env::args().count() > 5 { return 1 } else { return 2 }; #[allow(unreachable_code)] { x } })); }
X
for e in 2021 2024; do rustc --edition $e -A warnings -o ~/nv/n ~/nv/n.rs 2>&1 | head -20; echo "edition $e"; ~/nv/n; done; rm -rf ~/nv
