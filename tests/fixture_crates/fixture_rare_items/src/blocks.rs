//! Each kind of item in the block of a const, and of a static.
//!
//! The two modules have different names, because the parser rejects a package with two modules of one path, also when
//! each is in a block of its own.
#![allow(dead_code, unused_imports, unused_macros)]

const IN_CONST: () = {
    fn in_block() {}
    struct InBlock;
    enum Choice {
        One,
    }
    union Bits {
        whole: u8,
    }
    type Alias = InBlock;
    trait Behaviour {}
    impl Behaviour for Alias {}
    const NUMBER: u8 = 1;
    static TEXT: &str = "";
    macro_rules! nothing {
        () => {};
    }
    use core::fmt::Debug;
    mod in_const {}
};

static IN_STATIC: () = {
    fn in_block() {}
    struct InBlock;
    enum Choice {
        One,
    }
    union Bits {
        whole: u8,
    }
    type Alias = InBlock;
    trait Behaviour {}
    impl Behaviour for Alias {}
    const NUMBER: u8 = 1;
    static TEXT: &str = "";
    macro_rules! nothing {
        () => {};
    }
    use core::fmt::Debug;
    mod in_static {}
};
