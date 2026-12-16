//! The method table, generated from `Command`. Owned by stream S9.

pub use pabrica_core::MethodInfo;

/// Name and one-line help for every method.
pub fn method_table() -> &'static [MethodInfo] {
    pabrica_core::Command::METHODS
}
