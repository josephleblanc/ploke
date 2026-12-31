// The path after `sym` in `asm!` is a value like any other: the function of the block, not the outer one.
extern "C" fn run() { println!("root::run") }
fn main() { extern "C" fn run() { println!("block run") } unsafe { std::arch::asm!("call {f}", f = sym run, clobber_abi("C")) } }
