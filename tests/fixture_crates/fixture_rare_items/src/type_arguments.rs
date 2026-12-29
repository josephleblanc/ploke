//! Paths with arguments that say what a function takes and gives, or what an associated type is.

pub fn call(function: impl Fn(u8) -> u16) -> u16 {
    function(1)
}

pub fn sum(numbers: impl Iterator<Item = u32>) -> u32 {
    numbers.sum()
}

pub fn copies(texts: impl Iterator<Item: Clone>) -> usize {
    texts.count()
}
