//! NAT traversal beyond librqbit's built-in UPnP: NAT-PMP/PCP port mapping,
//! CGNAT detection, and reachability reporting (RESEARCH.md §4).
//!
//! At daemon startup we try, in parallel, to open an inbound port on the home
//! gateway via **UPnP-IGD** (`igd-next`) and **NAT-PMP/PCP** (`crab_nat`),
//! keeping whichever succeeds and renewing the lease. We then classify the
//! external address: a public IP means we're a reachable seeder; an RFC1918 or
//! `100.64/10` (CGNAT) external IP means port mapping only reached an inner NAT
//! layer and we are likely *not* reachable — the case that needs a relay (M5).
//!
//! Everything degrades gracefully: no gateway, no UPnP, or a timeout simply
//! yields a "not reachable / unknown" status rather than an error, and never
//! blocks daemon startup (the manager runs as a background task).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

/// How the inbound port was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NatMethod {
    Upnp,
    NatPmpPcp,
}

impl NatMethod {
    pub fn label(self) -> &'static str {
        match self {
            NatMethod::Upnp => "UPnP",
            NatMethod::NatPmpPcp => "NAT-PMP/PCP",
        }
    }
}

/// Coarse reachability verdict shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reachability {
    /// A public inbound port is open — we're a reachable seeder.
    Reachable,
    /// Behind CGNAT / double-NAT: mapping only reached a private layer.
    Cgnat,
    /// No mapping; reachability unknown (outbound still works).
    Unknown,
}

impl Reachability {
    pub fn label(self) -> &'static str {
        match self {
            Reachability::Reachable => "reachable",
            Reachability::Cgnat => "CGNAT",
            Reachability::Unknown => "unknown",
        }
    }
}

/// Snapshot of NAT state, surfaced via `/health` and the TUI top bar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NatStatus {
    pub reachability: Reachability,
    pub method: Option<NatMethod>,
    pub external_ip: Option<IpAddr>,
    pub mapped_port: Option<u16>,
    /// A global IPv6 address on this host, if any (NAT often vanishes on v6).
    pub ipv6: Option<Ipv6Addr>,
    /// Human-readable note (why we're in this state).
    pub note: String,
}

impl Default for NatStatus {
    fn default() -> Self {
        Self {
            reachability: Reachability::Unknown,
            method: None,
            external_ip: None,
            mapped_port: None,
            ipv6: None,
            note: "probing…".to_string(),
        }
    }
}

/// One discovery + mapping attempt. Returns the resulting status; the caller
/// stores it and (on success) schedules renewal.
pub async fn probe(listen_port: u16, enable_mapping: bool) -> NatStatus {
    let ipv6 = global_ipv6();
    let local_v4 = match local_ipv4() {
        Some(ip) => ip,
        None => {
            return NatStatus {
                reachability: Reachability::Unknown,
                ipv6,
                note: "no outbound IPv4 interface".into(),
                ..Default::default()
            };
        }
    };

    if !enable_mapping {
        return NatStatus {
            reachability: if ipv6.is_some() {
                Reachability::Reachable
            } else {
                Reachability::Unknown
            },
            ipv6,
            note: if ipv6.is_some() {
                "port mapping disabled; global IPv6 present".into()
            } else {
                "port mapping disabled".into()
            },
            ..Default::default()
        };
    }

    // Discover our true public IP (STUN) and try to open a port — concurrently.
    let upnp = try_upnp(local_v4, listen_port);
    let pcp = try_pcp(local_v4, listen_port);
    let stun = stun_public_ip();
    let (upnp, pcp, public) = tokio::join!(upnp, pcp, stun);

    let mapping = upnp.or(pcp);

    // CGNAT detection (RESEARCH.md §4.5): the authoritative external address is
    // the STUN public IP. The UPnP gateway's reported WAN IP, when it differs
    // from the STUN public IP, reveals a *second* NAT above the home gateway.
    let gateway_wan = mapping.as_ref().and_then(|m| m.wan_ip);
    let external = public.or(gateway_wan);

    let (reachability, note) = classify(public, gateway_wan, mapping.is_some(), ipv6.is_some());

    if let Some(m) = &mapping {
        info!(
            method = m.method.label(),
            port = m.external_port,
            external = ?external,
            verdict = reachability.label(),
            "NAT mapping established"
        );
    }

    NatStatus {
        reachability,
        method: mapping.as_ref().map(|m| m.method),
        external_ip: external,
        mapped_port: mapping.as_ref().map(|m| m.external_port),
        ipv6,
        note,
    }
}

/// Result of a successful port mapping.
struct Mapping {
    method: NatMethod,
    /// The gateway's reported WAN IP (UPnP only; `None` for NAT-PMP/PCP).
    wan_ip: Option<IpAddr>,
    external_port: u16,
}

async fn try_upnp(local_v4: Ipv4Addr, port: u16) -> Option<Mapping> {
    use igd_next::aio::tokio as igd;
    use igd_next::{PortMappingProtocol, SearchOptions};

    let opts = SearchOptions {
        timeout: Some(Duration::from_secs(3)),
        ..Default::default()
    };
    let gateway = match igd::search_gateway(opts).await {
        Ok(g) => g,
        Err(e) => {
            debug!(error = %e, "no UPnP gateway");
            return None;
        }
    };
    let external_ip = gateway.get_external_ip().await.ok()?;
    let local_addr = SocketAddr::new(IpAddr::V4(local_v4), port);
    if let Err(e) = gateway
        .add_port(PortMappingProtocol::TCP, port, local_addr, 3600, "seeder")
        .await
    {
        warn!(error = %e, "UPnP add_port failed");
        return None;
    }
    Some(Mapping {
        method: NatMethod::Upnp,
        wan_ip: Some(external_ip),
        external_port: port,
    })
}

async fn try_pcp(local_v4: Ipv4Addr, port: u16) -> Option<Mapping> {
    use crab_nat::{InternetProtocol, PortMapping, PortMappingOptions};

    // crab_nat needs the gateway IP; best-effort guess of the default gateway
    // as the `.1` host on our /24. If wrong, the request just times out.
    let gateway = IpAddr::V4(guess_gateway_v4(local_v4));
    let internal = NonZeroU16::new(port)?;
    let opts = PortMappingOptions {
        external_port: NonZeroU16::new(port),
        lifetime_seconds: Some(3600),
        timeout_config: None,
    };
    match PortMapping::new(
        gateway,
        IpAddr::V4(local_v4),
        InternetProtocol::Tcp,
        internal,
        opts,
    )
    .await
    {
        Ok(m) => {
            // NAT-PMP/PCP doesn't report the WAN IP in the mapping response, so
            // we leave `wan_ip` None and rely on the STUN public IP to classify.
            Some(Mapping {
                method: NatMethod::NatPmpPcp,
                wan_ip: None,
                external_port: m.external_port().get(),
            })
        }
        Err(e) => {
            debug!(error = ?e, "NAT-PMP/PCP mapping failed");
            None
        }
    }
}

/// Classify reachability from the STUN public IP, the UPnP gateway's WAN IP,
/// whether we opened an inbound port, and whether a global IPv6 exists.
///
/// The STUN public IP is authoritative. If it's CGNAT/private we're behind a
/// carrier NAT regardless of any home-router mapping. If the UPnP gateway's WAN
/// IP differs from the STUN public IP, there's a second NAT above the gateway
/// (double-NAT) — our mapping won't be reachable from the internet.
fn classify(
    public: Option<IpAddr>,
    gateway_wan: Option<IpAddr>,
    mapped: bool,
    has_ipv6: bool,
) -> (Reachability, String) {
    // A CGNAT/private public address is a definitive "not reachable over v4".
    if let Some(ip) = public {
        if is_private_or_cgnat(ip) {
            return (
                Reachability::Cgnat,
                "ISP carrier-grade NAT detected (private public IP); relay recommended".into(),
            );
        }
    }

    if mapped {
        // Double-NAT: the gateway thinks its WAN is X but the world sees Y.
        if let (Some(wan), Some(pub_ip)) = (gateway_wan, public) {
            if wan != pub_ip {
                return (
                    Reachability::Cgnat,
                    format!("double-NAT: gateway WAN {wan} ≠ public {pub_ip}; relay recommended"),
                );
            }
        }
        let where_ = public.map(|p| format!(" at {p}")).unwrap_or_default();
        return (
            Reachability::Reachable,
            format!("inbound port open{where_}"),
        );
    }

    // No inbound mapping: outbound works, but we can't confirm inbound.
    if has_ipv6 {
        (
            Reachability::Reachable,
            "no v4 mapping; reachable via global IPv6".into(),
        )
    } else {
        (
            Reachability::Unknown,
            "no inbound port mapping; reachability unconfirmed".into(),
        )
    }
}

/// True if an address is RFC1918 private or RFC6598 CGNAT space (v4), or not
/// globally routable (v6).
fn is_private_or_cgnat(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private() || is_cgnat_v4(v4) || v4.is_loopback() || v4.is_link_local()
        }
        IpAddr::V6(v6) => !is_global_v6(v6),
    }
}

/// Query a public STUN server for our internet-facing IP (RESEARCH.md §4.6's
/// STUN substitute). Minimal RFC 5389 binding request; v4 XOR-MAPPED-ADDRESS.
async fn stun_public_ip() -> Option<IpAddr> {
    use tokio::net::UdpSocket;

    const MAGIC: u32 = 0x2112_A442;
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    sock.connect("stun.l.google.com:19302").await.ok()?;

    // 20-byte binding request: type 0x0001, length 0, magic cookie, txn id.
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[4..8].copy_from_slice(&MAGIC.to_be_bytes());
    req[8..20].copy_from_slice(&[0x53, 0x45, 0x45, 0x44, 0x45, 0x52, 1, 2, 3, 4, 5, 6]);
    sock.send(&req).await.ok()?;

    let mut buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(2), sock.recv(&mut buf))
        .await
        .ok()?
        .ok()?;
    parse_stun_mapped_v4(&buf[..n])
}

/// Extract a v4 address from a STUN response (XOR-MAPPED-ADDRESS preferred,
/// MAPPED-ADDRESS fallback).
fn parse_stun_mapped_v4(buf: &[u8]) -> Option<IpAddr> {
    const MAGIC: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
    if buf.len() < 20 {
        return None;
    }
    let msg_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let end = (20 + msg_len).min(buf.len());
    let mut i = 20;
    while i + 4 <= end {
        let atype = u16::from_be_bytes([buf[i], buf[i + 1]]);
        let alen = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        let val_start = i + 4;
        let val_end = (val_start + alen).min(buf.len());
        let val = &buf[val_start..val_end];
        // 0x0020 XOR-MAPPED-ADDRESS, 0x0001 MAPPED-ADDRESS; both: [_, family, port(2), addr]
        if (atype == 0x0020 || atype == 0x0001) && val.len() >= 8 && val[1] == 0x01 {
            let mut a = [val[4], val[5], val[6], val[7]];
            if atype == 0x0020 {
                for k in 0..4 {
                    a[k] ^= MAGIC[k];
                }
            }
            return Some(IpAddr::V4(Ipv4Addr::from(a)));
        }
        i = val_start + ((alen + 3) & !3); // attributes are 4-byte aligned
    }
    None
}

/// RFC 6598 Carrier-Grade NAT shared address space: `100.64.0.0/10`.
fn is_cgnat_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

/// A v6 address that is global unicast (not loopback/link-local/ULA/unspecified).
fn is_global_v6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return false;
    }
    let seg0 = ip.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    let is_unique_local = (seg0 & 0xfe00) == 0xfc00; // fc00::/7
    !is_link_local && !is_unique_local
}

/// Discover the primary outbound IPv4 by inspecting the local end of a UDP
/// socket "connected" to a public address (no packets are actually sent).
fn local_ipv4() -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4),
        _ => None,
    }
}

/// Discover a global IPv6 address the same way, if the host has v6.
fn global_ipv6() -> Option<Ipv6Addr> {
    let sock = std::net::UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((
        Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888),
        80,
    ))
    .ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V6(v6) if is_global_v6(v6) => Some(v6),
        _ => None,
    }
}

/// Best-effort default-gateway guess: the `.1` host of our /24.
fn guess_gateway_v4(local: Ipv4Addr) -> Ipv4Addr {
    let o = local.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgnat_range_detected() {
        assert!(is_cgnat_v4(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(is_cgnat_v4(Ipv4Addr::new(100, 127, 255, 254)));
        assert!(!is_cgnat_v4(Ipv4Addr::new(100, 63, 0, 1)));
        assert!(!is_cgnat_v4(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(!is_cgnat_v4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    #[test]
    fn classify_reachable_when_public_and_mapped() {
        let (r, _) = classify(Some(v4(1, 2, 3, 4)), Some(v4(1, 2, 3, 4)), true, false);
        assert_eq!(r, Reachability::Reachable);
    }

    #[test]
    fn classify_cgnat_when_public_is_private() {
        // STUN public IP in CGNAT space → carrier NAT regardless of mapping.
        let (r, _) = classify(Some(v4(100, 64, 0, 5)), None, true, false);
        assert_eq!(r, Reachability::Cgnat);
    }

    #[test]
    fn classify_double_nat_when_wan_differs_from_public() {
        let (r, _) = classify(Some(v4(203, 0, 113, 9)), Some(v4(8, 8, 8, 8)), true, false);
        assert_eq!(r, Reachability::Cgnat);
    }

    #[test]
    fn classify_unknown_without_mapping_or_ipv6() {
        let (r, _) = classify(Some(v4(1, 2, 3, 4)), None, false, false);
        assert_eq!(r, Reachability::Unknown);
        let (r, _) = classify(Some(v4(1, 2, 3, 4)), None, false, true);
        assert_eq!(r, Reachability::Reachable); // global IPv6 path
    }

    #[test]
    fn stun_parse_xor_mapped_address() {
        // Synthetic STUN success response with XOR-MAPPED-ADDRESS = 203.0.113.5:1234.
        let magic = [0x21u8, 0x12, 0xA4, 0x42];
        let ip = [203u8, 0, 113, 5];
        let xip = [
            ip[0] ^ magic[0],
            ip[1] ^ magic[1],
            ip[2] ^ magic[2],
            ip[3] ^ magic[3],
        ];
        let xport = (1234u16 ^ 0x2112).to_be_bytes();
        let mut buf = vec![0u8; 20];
        buf[0..2].copy_from_slice(&0x0101u16.to_be_bytes()); // binding success
        buf[2..4].copy_from_slice(&12u16.to_be_bytes()); // attr length
        buf[4..8].copy_from_slice(&magic);
        // attribute: type 0x0020, len 8, [0, family=1, port, addr]
        buf.extend_from_slice(&0x0020u16.to_be_bytes());
        buf.extend_from_slice(&8u16.to_be_bytes());
        buf.extend_from_slice(&[
            0x00, 0x01, xport[0], xport[1], xip[0], xip[1], xip[2], xip[3],
        ]);
        assert_eq!(parse_stun_mapped_v4(&buf), Some(v4(203, 0, 113, 5)));
    }

    #[test]
    fn global_v6_classification() {
        assert!(is_global_v6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)));
        assert!(!is_global_v6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))); // link-local
        assert!(!is_global_v6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 1))); // ULA
        assert!(!is_global_v6(Ipv6Addr::LOCALHOST));
    }

    #[test]
    fn gateway_guess_is_dot_one() {
        assert_eq!(
            guess_gateway_v4(Ipv4Addr::new(192, 168, 7, 42)),
            Ipv4Addr::new(192, 168, 7, 1)
        );
    }
}
