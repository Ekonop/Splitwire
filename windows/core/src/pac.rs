//! PAC serving. The implementation is shared with the Linux client (`splitwire-shared`), so
//! both ports emit byte-identical scripts; this shim keeps the Windows `crate::pac::*` API.

pub use splitwire_shared::pac::*;
