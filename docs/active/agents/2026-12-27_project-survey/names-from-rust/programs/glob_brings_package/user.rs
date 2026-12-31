// Row 6 of our page: a module that comes through a glob of another package is before the package of the same name.
use mid::*;
fn main() { dep::run(); ::dep::run() }
