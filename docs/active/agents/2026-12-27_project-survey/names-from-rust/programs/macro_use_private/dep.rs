macro_rules! hidden { () => { println!("dep::hidden") } } pub(crate) use hidden;
