// Names go through a package that names itself.
use dep::sub::root::sub::_run as r;
fn main() { r(); dep::sub::root::run() }
