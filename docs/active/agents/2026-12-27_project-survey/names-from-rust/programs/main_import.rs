mod other { pub fn start() { println!("other::start") } }
use other::start as main;
