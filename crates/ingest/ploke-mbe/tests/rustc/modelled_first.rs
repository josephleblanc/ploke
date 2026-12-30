//! As `modelled.rs`, for version 1 of `thiserror`.
#![allow(dead_code)]
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{a} {b} {}", .b.len(), b = 1)]
struct OldArguments<T, U: Clone> {
    a: T,
    b: Vec<U>,
}
#[derive(Debug, Error)]
enum OldFaults<T: std::error::Error + 'static, U> {
    #[error("io")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Any(T),
    #[error("{0:?}")]
    Shown(U),
}
#[derive(Debug, Error)]
#[error("x")]
struct OldSourced {
    #[source]
    a: std::io::Error,
}
