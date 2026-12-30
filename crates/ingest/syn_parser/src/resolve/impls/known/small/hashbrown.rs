//! The same for `hashbrown`, a package from crates.io that `std` is made of.

/// `std` asks for this feature.
#[cfg(feature = "small")]
pub struct HashMap<K, V> {
    table: *const (K, V),
    marker: core::marker::PhantomData<(K, V)>,
}

#[cfg(feature = "small")]
unsafe impl<K: Send, V: Send> Send for HashMap<K, V> {}

// An optional dependency is a feature too.
#[cfg(feature = "rayon")]
pub struct Parallel;
