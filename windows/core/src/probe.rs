//! Health checks with curl. The platform-agnostic parts (verdict mapping, SOCKS routing,
//! host normalisation and the shared endpoint list) live in `splitwire-shared`; this module
//! only re-exports them so the Windows client keeps its existing `crate::probe::*` API.

pub use splitwire_shared::probe::*;
