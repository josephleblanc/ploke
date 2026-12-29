//! Blocks of consts and statics inside of each other, and with items around their items.
#![allow(dead_code)]

const OUTER: () = {
    struct Own;
    static INNER: () = {
        struct Deepest;
        const LAST: u8 = 1;
    };
    mod around {
        struct InModule;
        const BLOCK: () = {
            struct InBoth;
        };
    }
    impl Own {
        const COUNT: u8 = {
            struct InItsBlock;
            1
        };
    }
    fn code() {
        struct InCode;
    }
};
