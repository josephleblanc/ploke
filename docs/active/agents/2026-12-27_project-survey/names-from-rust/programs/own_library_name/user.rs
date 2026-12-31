// The binary has an enum with the name of its own library.
#[allow(non_camel_case_types)] enum app {} impl app { fn run() { println!("enum app::run") } }
fn main() { app::run(); ::app::run() }
