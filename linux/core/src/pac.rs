//! PAC serving. The implementation is shared with the Windows client so both ports emit the
//! same script; this module only adds the Linux binding policy.

pub use splitwire_shared::pac::*;

/// Binds loopback (desktop) or the LAN gateway. `None` means loopback. A wildcard address
/// is rejected: the PAC reveals which domains are routed and must never be public.
pub fn start_for(bind: Option<std::net::Ipv4Addr>, preferred: u16) -> Result<PacServer, String> {
    let addr =
        std::net::SocketAddr::from((bind.unwrap_or(std::net::Ipv4Addr::LOCALHOST), preferred));
    PacServer::start_on(addr, preferred)
}
