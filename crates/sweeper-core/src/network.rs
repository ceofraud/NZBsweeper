//! Network interfaces, for the VPN check: which interface leads to each news server, and tying the
//! connections to one interface so nothing goes out over another.
//!
//! Interfaces are read with `getifaddrs` (Linux, macOS) or `GetAdaptersAddresses` (Windows). Whether
//! one is a VPN is a guess from its kind and name: point-to-point links, tunnel devices and the
//! adapters VPN apps install (WireGuard, OpenVPN's TAP, Wintun, …).

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};

use tokio::net::{TcpSocket, TcpStream};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkInterface {
    /// What the system calls it: `utun4`, `wg0`, on Windows the connection's name ("Ethernet", "Mullvad").
    pub name: String,
    /// On Windows the adapter's description ("WireGuard Tunnel", "TAP-Windows Adapter V9"); else empty.
    pub description: String,
    pub index: u32,
    /// Its addresses, without link-local ones (they reach no news server).
    pub addresses: Vec<IpAddr>,
    pub is_vpn: bool,
}

impl NetworkInterface {
    /// The name, with the description when it says more ("Ethernet 3 (TAP-Windows Adapter V9)").
    pub fn label(&self) -> String {
        if self.description.is_empty() || self.description == self.name {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.description)
        }
    }

    /// Whether `name` (from the settings) means this interface.
    pub fn is_named(&self, name: &str) -> bool {
        self.name == name || (!self.description.is_empty() && self.description == name)
    }
}

/// The interfaces that are up and have an address, VPNs first.
pub fn interfaces() -> Vec<NetworkInterface> {
    let mut list = platform::interfaces();
    list.retain(|i| !i.addresses.is_empty());
    list.sort_by_key(|i| !i.is_vpn);
    list
}

/// The interface the settings name, or with no name the first VPN, if it is connected.
pub fn choose<'a>(interfaces: &'a [NetworkInterface], name: &str) -> Option<&'a NetworkInterface> {
    if name.is_empty() {
        interfaces.iter().find(|i| i.is_vpn)
    } else {
        interfaces.iter().find(|i| i.is_named(name))
    }
}

/// The interface with this local address.
pub fn owning(interfaces: &[NetworkInterface], address: IpAddr) -> Option<&NetworkInterface> {
    interfaces.iter().find(|i| i.addresses.contains(&address))
}

/// The local address the system would send from to reach `target`, which tells the interface that
/// leads there. Nothing is sent: connecting a UDP socket only picks the route.
pub fn local_address_for(target: SocketAddr) -> io::Result<IpAddr> {
    let any: SocketAddr = if target.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let socket = UdpSocket::bind(any)?;
    socket.connect(target)?;
    Ok(socket.local_addr()?.ip())
}

/// The first address of `host`, looked up the way a connection to it would be. Blocks.
pub fn resolve(host: &str, port: u16) -> io::Result<SocketAddr> {
    (host, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address")))
}

/// Connects to `host`, through `via` alone when it is given: the socket is bound to one of the
/// interface's addresses and pinned to the interface, so it cannot fall back to another route.
pub async fn connect(host: &str, port: u16, via: Option<&NetworkInterface>) -> io::Result<TcpStream> {
    let Some(via) = via else { return TcpStream::connect((host, port)).await };
    let mut last = None;
    for target in tokio::net::lookup_host((host, port)).await? {
        let Some(&local) = via.addresses.iter().find(|a| a.is_ipv4() == target.is_ipv4()) else { continue };
        match connect_via(target, local, via).await {
            Ok(stream) => return Ok(stream),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::AddrNotAvailable, format!("{} has no address that reaches {host}", via.name))
    }))
}

async fn connect_via(target: SocketAddr, local: IpAddr, via: &NetworkInterface) -> io::Result<TcpStream> {
    let socket = if target.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    platform::pin(&socket, via, target.is_ipv4())?;
    socket.bind(SocketAddr::new(local, 0))?;
    socket.connect(target).await
}

fn is_link_local(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => a.is_link_local(),
        IpAddr::V6(a) => a.segments()[0] & 0xffc0 == 0xfe80,
    }
}

/// Names VPN apps give their adapters, lower case, found in a Windows adapter's name or description.
#[cfg(any(windows, test))]
const VPN_NAMES: &[&str] = &[
    "wireguard", "wintun", "tap-windows", "openvpn", "nordlynx", "mullvad", "proton", "expressvpn", "surfshark",
    "cyberghost", "private internet access", "pia", "windscribe", "ipvanish", "tunnelbear", "hotspot shield",
    "anyconnect", "cisco", "fortinet", "forticlient", "globalprotect", "pangp", "juniper", "pulse secure",
    "sonicwall", "zscaler", "tailscale", "vpn",
];

/// Unix interface name prefixes of tunnels and VPNs.
#[cfg(unix)]
const VPN_PREFIXES: &[&str] = &["tun", "tap", "wg", "utun", "ppp", "ipsec", "gpd", "cscotun", "nordlynx", "proton", "mullvad", "tailscale"];

#[cfg(unix)]
fn unix_name_is_vpn(name: &str) -> bool {
    let lower = name.to_lowercase();
    VPN_PREFIXES.iter().any(|p| lower.starts_with(p))
}

#[cfg(any(windows, test))]
fn windows_names_are_vpn(name: &str, description: &str) -> bool {
    let text = format!("{} {}", name.to_lowercase(), description.to_lowercase());
    // Whole words for the short ones: "pia" is also in "Olympia", "vpn" stands alone or starts a word.
    VPN_NAMES.iter().any(|v| {
        if v.len() > 4 {
            return text.contains(v);
        }
        text.split(|c: char| !c.is_alphanumeric()).any(|word| word == *v || (*v == "vpn" && word.starts_with("vpn")))
    })
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::ffi::CStr;

    pub fn interfaces() -> Vec<NetworkInterface> {
        let mut list: Vec<NetworkInterface> = Vec::new();
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `head` with a list that freeifaddrs releases below.
        if unsafe { libc::getifaddrs(&mut head) } != 0 {
            return list;
        }
        let mut entry = head;
        while !entry.is_null() {
            // SAFETY: a node of the list getifaddrs returned; it stays valid until freeifaddrs.
            let e = unsafe { &*entry };
            entry = e.ifa_next;
            let flags = e.ifa_flags as u32;
            if flags & libc::IFF_UP as u32 == 0 || flags & libc::IFF_LOOPBACK as u32 != 0 || e.ifa_name.is_null() {
                continue;
            }
            // SAFETY: a NUL-terminated name from getifaddrs.
            let name = unsafe { CStr::from_ptr(e.ifa_name) }.to_string_lossy().into_owned();
            let address = unsafe { address(e.ifa_addr) };
            let i = match list.iter().position(|i| i.name == name) {
                Some(i) => i,
                None => {
                    let c_name = std::ffi::CString::new(name.clone()).unwrap_or_default();
                    // SAFETY: a NUL-terminated name.
                    let index = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
                    let point_to_point = flags & libc::IFF_POINTOPOINT as u32 != 0;
                    let is_vpn = point_to_point || unix_name_is_vpn(&name) || linux_tunnel(&name);
                    list.push(NetworkInterface { name, description: String::new(), index, addresses: Vec::new(), is_vpn });
                    list.len() - 1
                }
            };
            if let Some(address) = address.filter(|a| !is_link_local(a)) {
                list[i].addresses.push(address);
            }
        }
        // SAFETY: the list from getifaddrs above, released once.
        unsafe { libc::freeifaddrs(head) };
        list
    }

    /// # Safety
    /// `addr` is null or points to a socket address of the family it names.
    unsafe fn address(addr: *const libc::sockaddr) -> Option<IpAddr> {
        if addr.is_null() {
            return None;
        }
        match unsafe { (*addr).sa_family } as i32 {
            libc::AF_INET => {
                let a = unsafe { &*(addr as *const libc::sockaddr_in) };
                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr))))
            }
            libc::AF_INET6 => {
                let a = unsafe { &*(addr as *const libc::sockaddr_in6) };
                Some(IpAddr::V6(Ipv6Addr::from(a.sin6_addr.s6_addr)))
            }
            _ => None,
        }
    }

    /// Linux tun and tap devices have `tun_flags`; WireGuard and other layer-3 tunnels have no hardware
    /// address type (`ARPHRD_NONE`, 65534).
    fn linux_tunnel(name: &str) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        let dir = std::path::Path::new("/sys/class/net").join(name);
        dir.join("tun_flags").exists() || std::fs::read_to_string(dir.join("type")).is_ok_and(|t| t.trim() == "65534")
    }

    /// Ties the socket to the interface, so the system cannot send it another way.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn pin(socket: &TcpSocket, via: &NetworkInterface, _ipv4: bool) -> io::Result<()> {
        // SO_BINDTODEVICE may need a privilege; without it the socket is still bound to the
        // interface's address, and with the interface gone that address is gone too.
        let _ = socket.bind_device(Some(via.name.as_bytes()));
        Ok(())
    }

    #[cfg(target_vendor = "apple")]
    pub fn pin(socket: &TcpSocket, via: &NetworkInterface, ipv4: bool) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let index = via.index as libc::c_int;
        let (level, option) = if ipv4 { (libc::IPPROTO_IP, libc::IP_BOUND_IF) } else { (libc::IPPROTO_IPV6, libc::IPV6_BOUND_IF) };
        // SAFETY: an int option on an open socket.
        let result = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                level,
                option,
                &index as *const libc::c_int as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    pub fn pin(_socket: &TcpSocket, _via: &NetworkInterface, _ipv4: bool) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_PPP,
        IF_TYPE_PROP_VIRTUAL, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF};

    pub fn interfaces() -> Vec<NetworkInterface> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        // u64s keep the buffer aligned for the structures written into it.
        let mut buffer: Vec<u64>;
        let mut tries = 0;
        loop {
            buffer = vec![0; (size as usize).div_ceil(8)];
            // SAFETY: the buffer holds `size` bytes; the call writes at most that and says when it needs more.
            let result = unsafe {
                GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buffer.as_mut_ptr().cast(), &mut size)
            };
            if result == NO_ERROR {
                break;
            }
            tries += 1;
            if result != ERROR_BUFFER_OVERFLOW || tries > 3 {
                return Vec::new();
            }
        }
        let mut list = Vec::new();
        let mut adapter = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !adapter.is_null() {
            // SAFETY: a node of the list GetAdaptersAddresses wrote into `buffer`, which outlives this loop.
            let a = unsafe { &*adapter };
            adapter = a.Next;
            if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let name = unsafe { wide(a.FriendlyName) };
            let description = unsafe { wide(a.Description) };
            let mut addresses = Vec::new();
            let mut unicast = a.FirstUnicastAddress;
            while !unicast.is_null() {
                // SAFETY: as above.
                let u = unsafe { &*unicast };
                unicast = u.Next;
                if let Some(address) = unsafe { address(u.Address.lpSockaddr.cast_const().cast::<u8>()) }.filter(|a| !is_link_local(a)) {
                    addresses.push(address);
                }
            }
            let kind_is_vpn = matches!(a.IfType, IF_TYPE_PPP | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL);
            let is_vpn = kind_is_vpn || windows_names_are_vpn(&name, &description);
            // SAFETY: reading the index from the union's only meaningful variant.
            let index = unsafe { a.Anonymous1.Anonymous.IfIndex };
            list.push(NetworkInterface { name, description, index, addresses, is_vpn });
        }
        list
    }

    /// # Safety
    /// `text` is null or a NUL-terminated UTF-16 string.
    unsafe fn wide(text: *const u16) -> String {
        if text.is_null() {
            return String::new();
        }
        let mut len = 0;
        while unsafe { *text.add(len) } != 0 {
            len += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
    }

    /// # Safety
    /// `addr` is null or points to a `SOCKADDR_IN` or `SOCKADDR_IN6` of the family it names. Read as
    /// bytes: the family at 0, an IPv4 address at 4, an IPv6 address at 8.
    unsafe fn address(addr: *const u8) -> Option<IpAddr> {
        if addr.is_null() {
            return None;
        }
        let family = unsafe { std::ptr::read_unaligned(addr as *const u16) };
        let bytes = |from: usize, len: usize| unsafe { std::slice::from_raw_parts(addr.add(from), len) };
        if family == AF_INET {
            let b: [u8; 4] = bytes(4, 4).try_into().ok()?;
            Some(IpAddr::V4(Ipv4Addr::from(b)))
        } else if family == AF_INET6 {
            let b: [u8; 16] = bytes(8, 16).try_into().ok()?;
            Some(IpAddr::V6(Ipv6Addr::from(b)))
        } else {
            None
        }
    }

    /// Sends only through the interface (`IP_UNICAST_IF`). Windows also keeps a socket bound to one of
    /// an interface's addresses on that interface (the strong host model).
    pub fn pin(socket: &TcpSocket, via: &NetworkInterface, ipv4: bool) -> io::Result<()> {
        use std::os::windows::io::AsRawSocket;
        // IPv4 takes the index in network byte order, IPv6 in host order.
        let (level, option, value) =
            if ipv4 { (IPPROTO_IP, IP_UNICAST_IF, via.index.to_be()) } else { (IPPROTO_IPV6, IPV6_UNICAST_IF, via.index) };
        // SAFETY: a DWORD option on an open socket.
        let result = unsafe {
            windows_sys::Win32::Networking::WinSock::setsockopt(
                socket.as_raw_socket() as usize,
                level,
                option,
                (&value as *const u32).cast(),
                std::mem::size_of::<u32>() as i32,
            )
        };
        if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_vpn_adapters_on_windows() {
        assert!(windows_names_are_vpn("Mullvad", "Mullvad Tunnel"));
        assert!(windows_names_are_vpn("Ethernet 3", "TAP-Windows Adapter V9"));
        assert!(windows_names_are_vpn("Local Area Connection", "WireGuard Tunnel"));
        assert!(windows_names_are_vpn("ProtonVPN", "ProtonVPN TUN"));
        assert!(windows_names_are_vpn("Work", "Cisco AnyConnect Secure Mobility Client Virtual Miniport Adapter"));
        assert!(windows_names_are_vpn("VPN - Office", ""));
        assert!(!windows_names_are_vpn("Ethernet", "Intel(R) Ethernet Connection I219-V"));
        assert!(!windows_names_are_vpn("Wi-Fi", "Realtek RTL8852BE WiFi 6 802.11ax PCIe Adapter"));
        assert!(!windows_names_are_vpn("Olympia", "Some Adapter"));
    }

    #[cfg(unix)]
    #[test]
    fn recognizes_tunnel_names_on_unix() {
        for name in ["utun4", "wg0", "tun0", "ppp0", "ipsec0", "nordlynx", "tailscale0"] {
            assert!(unix_name_is_vpn(name), "{name}");
        }
        for name in ["en0", "eth0", "wlan0", "enp3s0", "bridge0"] {
            assert!(!unix_name_is_vpn(name), "{name}");
        }
    }

    #[test]
    fn chooses_the_named_interface_or_the_first_vpn() {
        let interface = |name: &str, is_vpn| NetworkInterface {
            name: name.into(),
            description: String::new(),
            index: 1,
            addresses: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))],
            is_vpn,
        };
        let list = vec![interface("wg0", true), interface("en0", false)];
        assert_eq!(choose(&list, "").unwrap().name, "wg0");
        assert_eq!(choose(&list, "en0").unwrap().name, "en0");
        assert!(choose(&list, "utun3").is_none());
        assert!(choose(&[interface("en0", false)], "").is_none());
    }

    #[test]
    fn finds_the_route_to_the_loopback() {
        let local = local_address_for((Ipv4Addr::LOCALHOST, 119).into()).unwrap();
        assert!(local.is_loopback());
    }

    #[test]
    fn refuses_a_server_the_interface_has_no_address_for() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ipv6_only = NetworkInterface {
            name: "wg9".into(),
            description: String::new(),
            index: 0,
            addresses: vec![IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2))],
            is_vpn: true,
        };
        let error = runtime.block_on(connect("127.0.0.1", 119, Some(&ipv6_only))).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AddrNotAvailable);
        assert!(error.to_string().contains("wg9"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn connects_through_the_given_interface() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let lo = NetworkInterface {
            name: "lo".into(),
            description: String::new(),
            index: unsafe { libc::if_nametoindex(c"lo".as_ptr()) },
            addresses: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            is_vpn: true,
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let stream = runtime.block_on(connect("127.0.0.1", port, Some(&lo))).unwrap();
        assert_eq!(stream.local_addr().unwrap().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn lists_interfaces_without_link_local_addresses() {
        for i in interfaces() {
            assert!(!i.addresses.is_empty());
            assert!(i.addresses.iter().all(|a| !is_link_local(a)), "{i:?}");
        }
    }
}
