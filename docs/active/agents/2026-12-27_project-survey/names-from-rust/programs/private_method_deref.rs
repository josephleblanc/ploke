// edition: 2021
// After tests/ui/privacy/restricted/lookup-ignores-private.rs: a private method does not end the search.
mod m {
    pub struct Outer(pub Inner);
    pub struct Inner;
    impl Outer { fn run(&self) { println!("Outer::run"); } pub fn own(&self) { self.run(); } }
    impl Inner { pub fn run(&self) { println!("Inner::run"); } }
    impl std::ops::Deref for Outer { type Target = Inner; fn deref(&self) -> &Inner { &self.0 } }
}
fn main() { let x = m::Outer(m::Inner); x.run(); x.own(); }
