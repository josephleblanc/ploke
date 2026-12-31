fn wrap<T>(t: T) -> Option<T> { Some(t) }
fn one(s: String) { let b: other::List = wrap(&s); }
fn two(s: String) { let c: Option<other::Name> = wrap(&s); }
