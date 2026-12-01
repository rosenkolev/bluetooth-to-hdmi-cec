use std::net::{IpAddr, SocketAddr, UdpSocket};

/// Local IP used to reach `target` (no packet is sent).
fn local_ip_for(target: SocketAddr) -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(target).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// The address the web UI was last opened with. On a Docker bridge network the container's
/// own address is not reachable from the LAN, but this one is.
static SEEN: std::sync::Mutex<Option<IpAddr>> = std::sync::Mutex::new(None);

pub fn seen(ip: IpAddr) {
    if !ip.is_loopback() && !ip.is_unspecified() {
        *SEEN.lock().unwrap() = Some(ip);
    }
}

/// Main LAN IP of this host: ADVERTISE_IP, else the address the web UI was opened with,
/// else the address of the default route.
pub fn local_ip() -> Option<IpAddr> {
    if let Some(ip) = std::env::var("ADVERTISE_IP").ok().and_then(|ip| ip.parse().ok()) {
        return Some(ip);
    }
    if let Some(ip) = *SEEN.lock().unwrap() {
        return Some(ip);
    }
    local_ip_for("239.255.255.250:1900".parse().unwrap())
        .filter(|ip| !ip.is_unspecified())
        .or_else(|| local_ip_for("192.0.2.1:80".parse().unwrap()))
}
