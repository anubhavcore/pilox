//! Whether anything listens on a loopback TCP port, read from the system's listener table: the
//! OBS probe (ARCHITECTURE §9.9) opens no socket while OBS is absent.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
/// Listener rows read: capped (a PC has a few dozen).
const MAX_ROWS: usize = 4096;

/// The port number of a MIB row's `dwLocalPort` (network byte order in the low word). Pure.
pub fn row_port(dw: u32) -> u16 {
    u16::from_be(dw as u16)
}

/// The table rows of one address family; empty on failure.
fn listeners<T: Copy>(af: u32) -> Vec<T> {
    let mut size = 0u32;
    // SAFETY: a size query (null buffer); fills `size`.
    let r =
        unsafe { GetExtendedTcpTable(None, &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0) };
    if r != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 {
        return Vec::new();
    }
    // Room for a few rows added between the two calls; u64 words keep the rows aligned.
    let mut buf = vec![0u64; (size as usize + 1024).div_ceil(8)];
    let mut len = (buf.len() * 8) as u32;
    // SAFETY: `buf` is `len` bytes, 8-byte aligned, and lives for the call.
    let r = unsafe {
        GetExtendedTcpTable(
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            false,
            af,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if r != NO_ERROR.0 {
        return Vec::new();
    }
    // The table is a u32 count followed by the rows at the row type's alignment.
    let count = (buf[0] & 0xFFFF_FFFF) as usize;
    let first = std::mem::align_of::<T>().max(4);
    let room = (len as usize).saturating_sub(first) / std::mem::size_of::<T>();
    let n = count.min(room).min(MAX_ROWS);
    // SAFETY: `n` rows of T start at offset `first` inside the filled part of the buffer.
    unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>().add(first).cast::<T>(), n).to_vec()
    }
}

/// A loopback address that reaches a listener on `port`, if any (IPv4 first).
pub fn loopback_listener(port: u16) -> Option<SocketAddr> {
    let v4 = listeners::<MIB_TCPROW_OWNER_PID>(AF_INET);
    let any_or_lo = |a: u32| {
        let ip = Ipv4Addr::from(u32::from_be(a));
        ip.is_unspecified() || ip.is_loopback()
    };
    if v4
        .iter()
        .any(|r| row_port(r.dwLocalPort) == port && any_or_lo(r.dwLocalAddr))
    {
        return Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    }
    let v6 = listeners::<MIB_TCP6ROW_OWNER_PID>(AF_INET6);
    if v6.iter().any(|r| {
        let ip = Ipv6Addr::from(r.ucLocalAddr);
        row_port(r.dwLocalPort) == port && (ip.is_unspecified() || ip.is_loopback())
    }) {
        return Some(SocketAddr::from((Ipv6Addr::LOCALHOST, port)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_read_in_network_order() {
        // 4455 = 0x1167, stored as the bytes 0x11 0x67 in the low word.
        assert_eq!(row_port(u32::from(u16::from_ne_bytes([0x11, 0x67]))), 4455);
        assert_eq!(
            row_port(0xABCD_0000 | u32::from(u16::from_ne_bytes([0x00, 0x50]))),
            80
        );
    }

    #[test]
    fn a_closed_port_has_no_listener() {
        // Port 1 (tcpmux) is not served on a Windows desktop.
        assert_eq!(loopback_listener(1), None);
    }
}

/// A network's category as Windows sets it (Settings › Network › the network's profile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Public,
    Private,
    Domain,
}

/// What an adapter is, for the remote's wording and the Settings page it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterKind {
    WiFi,
    Ethernet,
    Other,
}

/// An up IPv4 adapter as the phone remote sees it (Step 9a).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    /// The adapter's GUID text ("{…}"), what settings.json `deck.adapter` saves.
    pub id: String,
    pub name: String,
    pub description: String,
    pub if_type: u32,
    /// It has a default gateway (a router a phone can share).
    pub gateway: bool,
    /// Its first usable IPv4 address.
    pub ipv4: Option<Ipv4Addr>,
    /// The category of the network it is connected to (None: Windows lists no network for it).
    pub category: Option<Category>,
}

const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_PPP: u32 = 23;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_PROP_VIRTUAL: u32 = 53;
const IF_TYPE_WIFI: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

impl Adapter {
    pub fn kind(&self) -> AdapterKind {
        match self.if_type {
            IF_TYPE_WIFI => AdapterKind::WiFi,
            IF_TYPE_ETHERNET => AdapterKind::Ethernet,
            _ => AdapterKind::Other,
        }
    }
}

/// Adapters kept after ranking: capped (a PC has a handful).
pub const MAX_ADAPTERS: usize = 16;
/// Adapters read from the system list before filtering: capped.
const MAX_RAW_ADAPTERS: usize = 64;

/// Names and descriptions of adapters no phone can reach: virtual switches, VPNs, VMs.
const VIRTUAL_MARKS: [&str; 10] = [
    "vethernet",
    "wsl",
    "hyper-v",
    "docker",
    "vpn",
    "wireguard",
    "tailscale",
    "zerotier",
    "vmware",
    "virtualbox",
];

/// A usable LAN address: not unspecified, loopback or link-local (169.254/16). Pure.
pub fn usable_lan(a: Ipv4Addr) -> bool {
    !a.is_unspecified() && !a.is_loopback() && !a.is_link_local() && !a.is_broadcast()
}

/// A virtual, tunnel or VPN adapter (by type, name or description, case-insensitive). Pure.
pub fn is_virtual(a: &Adapter) -> bool {
    if matches!(
        a.if_type,
        IF_TYPE_LOOPBACK | IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL
    ) {
        return true;
    }
    [&a.name, &a.description].iter().any(|s| {
        let s = s.to_lowercase();
        VIRTUAL_MARKS.iter().any(|m| s.contains(m))
            // "TAP-Windows Adapter": a whole word, so "laptop" is not one.
            || s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "tap")
    })
}

/// The adapters a phone could reach, best first: no loopback, APIPA, tunnel, PPP or virtual
/// adapter; one with a gateway before one without, Wi-Fi and Ethernet before anything else,
/// otherwise the system's order. At most `MAX_ADAPTERS`. Pure.
pub fn rank_adapters(mut list: Vec<Adapter>) -> Vec<Adapter> {
    list.retain(|a| a.ipv4.is_some_and(usable_lan) && !is_virtual(a));
    list.sort_by_key(|a| (!a.gateway, a.kind() == AdapterKind::Other));
    list.truncate(MAX_ADAPTERS);
    list
}

/// The adapter the remote binds: the saved one when it is still present (by GUID, or by name),
/// else the best ranked. Pure.
pub fn pick_adapter(ranked: &[Adapter], saved: &str) -> Option<usize> {
    let saved = saved.trim();
    if !saved.is_empty() && !saved.eq_ignore_ascii_case("auto") {
        if let Some(i) = ranked
            .iter()
            .position(|a| a.id.eq_ignore_ascii_case(saved) || a.name == saved)
        {
            return Some(i);
        }
    }
    (!ranked.is_empty()).then_some(0)
}

/// "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}", the form of `IP_ADAPTER_ADDRESSES.AdapterName`.
/// Pure.
pub fn guid_text(g: &windows::core::GUID) -> String {
    let d4 = g.data4;
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1, g.data2, g.data3, d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]
    )
}

/// The up IPv4 adapters (GetAdaptersAddresses), unranked, without categories.
fn raw_adapters() -> Vec<Adapter> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
        GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let family = u32::from(AF_INET.0);
    let mut size = 0u32;
    // SAFETY: a size query (no buffer); fills `size`.
    let r = unsafe { GetAdaptersAddresses(family, flags, None, None, &mut size) };
    if r != ERROR_BUFFER_OVERFLOW || size == 0 {
        return Vec::new();
    }
    // Room for an adapter added between the calls; u64 words keep the records aligned.
    let mut buf = vec![0u64; (size as usize + 4096).div_ceil(8)];
    let mut len = (buf.len() * 8) as u32;
    let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: `buf` is `len` bytes, 8-byte aligned, and outlives every pointer read below.
    let r = unsafe { GetAdaptersAddresses(family, flags, None, Some(first), &mut len) };
    if r != NO_ERROR.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut p = first.cast_const();
    // SAFETY: the list and every string and address it points to live inside `buf`, filled
    // by the successful call above; each `Next` is null or the next record in the buffer.
    unsafe {
        while !p.is_null() && out.len() < MAX_RAW_ADAPTERS {
            let a = &*p;
            p = a.Next;
            if a.OperStatus != IfOperStatusUp {
                continue;
            }
            let mut ipv4 = None;
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() && ipv4.is_none() {
                let sa = (*u).Address.lpSockaddr;
                if !sa.is_null() && (*sa).sa_family == AF_INET {
                    let sin = &*sa.cast::<SOCKADDR_IN>();
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                    if usable_lan(ip) {
                        ipv4 = Some(ip);
                    }
                }
                u = (*u).Next;
            }
            out.push(Adapter {
                id: a.AdapterName.to_string().unwrap_or_default(),
                name: a.FriendlyName.to_string().unwrap_or_default(),
                description: a.Description.to_string().unwrap_or_default(),
                if_type: a.IfType,
                gateway: !a.FirstGatewayAddress.is_null(),
                ipv4,
                category: None,
            });
        }
    }
    out
}

/// The category of each connected network's adapters (INetworkListManager), by adapter GUID
/// text. Blocking COM: T2 (MTA) only. Reads only.
fn adapter_categories() -> windows::core::Result<Vec<(String, Category)>> {
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
        NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    let mut out = Vec::new();
    // SAFETY: COM calls on live interfaces owned by this function (T2, MTA); the out-arrays
    // are one-slot locals.
    unsafe {
        let nlm: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        let nets = nlm.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        for _ in 0..MAX_ADAPTERS {
            let mut slot = [None];
            let mut n = 0u32;
            if nets.Next(&mut slot, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            let Some(net) = slot[0].take() else { break };
            let category = match net.GetCategory()? {
                NLM_NETWORK_CATEGORY_PRIVATE => Category::Private,
                NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => Category::Domain,
                _ => Category::Public,
            };
            let conns = net.GetNetworkConnections()?;
            for _ in 0..MAX_ADAPTERS {
                let mut c = [None];
                let mut k = 0u32;
                if conns.Next(&mut c, Some(&mut k)).is_err() || k == 0 {
                    break;
                }
                let Some(conn) = c[0].take() else { break };
                if out.len() < MAX_ADAPTERS {
                    out.push((guid_text(&conn.GetAdapterId()?), category));
                }
            }
        }
    }
    Ok(out)
}

/// The adapters a phone could reach with their network's category, best first
/// (`rank_adapters`). Blocking: T2 only. Reads only; nothing is changed.
pub fn lan_adapters() -> Vec<Adapter> {
    let mut list = raw_adapters();
    match adapter_categories() {
        Ok(cats) => {
            for a in &mut list {
                a.category = cats
                    .iter()
                    .find(|(id, _)| id.eq_ignore_ascii_case(&a.id))
                    .map(|(_, c)| *c);
            }
        }
        Err(e) => crate::log!("net: network list failed 0x{:08X}", e.code().0 as u32),
    }
    rank_adapters(list)
}

/// Calls `callback` (on a system thread) when an IPv4 address appears or goes away, while it
/// exists. The callback must only post an event.
pub struct AddressWatch(windows::Win32::Foundation::HANDLE);

// SAFETY: the notification handle is a process-wide value; CancelMibChangeNotify2 may be
// called from any thread.
unsafe impl Send for AddressWatch {}

/// `AddressWatch`'s callback.
pub type WatchFn = fn();

impl AddressWatch {
    pub fn new(callback: WatchFn) -> Option<Self> {
        use windows::Win32::NetworkManagement::IpHelper::{
            NotifyUnicastIpAddressChange, MIB_NOTIFICATION_TYPE, MIB_UNICASTIPADDRESS_ROW,
        };
        use windows::Win32::Networking::WinSock::AF_INET;
        unsafe extern "system" fn tramp(
            ctx: *const core::ffi::c_void,
            _row: *const MIB_UNICASTIPADDRESS_ROW,
            _kind: MIB_NOTIFICATION_TYPE,
        ) {
            // SAFETY: `ctx` is the `WatchFn` passed to the registration below, a plain 'static
            // function pointer.
            let f: WatchFn =
                unsafe { std::mem::transmute::<*const core::ffi::c_void, WatchFn>(ctx) };
            f();
        }
        let mut h = windows::Win32::Foundation::HANDLE::default();
        // SAFETY: `tramp` and `callback` are 'static functions; `h` is a live local.
        let r = unsafe {
            NotifyUnicastIpAddressChange(
                AF_INET,
                Some(tramp),
                Some(callback as *const core::ffi::c_void),
                false,
                &mut h,
            )
        };
        (r == NO_ERROR).then_some(Self(h))
    }
}

impl Drop for AddressWatch {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful registration and is cancelled once; the
        // call waits for a running callback to return.
        unsafe {
            let _ = windows::Win32::NetworkManagement::IpHelper::CancelMibChangeNotify2(self.0);
        }
    }
}

/// Signals `ev` whenever `listener` has a connection to accept (WSAEventSelect FD_ACCEPT); the
/// listener becomes non-blocking. The Deck's accept thread waits on it with its stop event, so
/// it uses no CPU while idle and needs no wake-up connection to stop.
pub fn signal_on_accept(
    listener: &std::net::TcpListener,
    ev: &crate::platform::Event,
) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{WSAEventSelect, FD_ACCEPT, SOCKET, WSAEVENT};
    // SAFETY: both the socket and the event are live for the call and owned by the caller,
    // which keeps the event alive as long as the listener.
    let r = unsafe {
        WSAEventSelect(
            SOCKET(listener.as_raw_socket() as usize),
            Some(WSAEVENT(ev.raw().0 as isize)),
            FD_ACCEPT as i32,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Signals `ev` when the peer sends or closes, and when the socket can take more data after a
/// send would have blocked (FD_READ | FD_CLOSE | FD_WRITE); the socket becomes non-blocking.
/// Screen mirroring (Step 9c) waits on it beside the capture and stop events.
pub fn signal_on_rw(s: &std::net::TcpStream, ev: &crate::platform::Event) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        WSAEventSelect, FD_CLOSE, FD_READ, FD_WRITE, SOCKET, WSAEVENT,
    };
    // SAFETY: both the socket and the event are live for the call and owned by the caller,
    // which keeps the event alive as long as the session runs.
    let r = unsafe {
        WSAEventSelect(
            SOCKET(s.as_raw_socket() as usize),
            Some(WSAEVENT(ev.raw().0 as isize)),
            (FD_READ | FD_CLOSE | FD_WRITE) as i32,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// An accepted socket inherits its listener's event selection and non-blocking mode: both are
/// undone so the connection thread reads and writes with plain blocking calls and timeouts.
pub fn plain_blocking(s: &std::net::TcpStream) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{WSAEventSelect, SOCKET};
    // SAFETY: the socket is live for the call; no event is associated.
    let r = unsafe { WSAEventSelect(SOCKET(s.as_raw_socket() as usize), None, 0) };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    s.set_nonblocking(false)
}

/// Ends a connection another thread may be blocked reading: Windows does not wake a blocking
/// recv on shutdown alone, so the socket's pending I/O is cancelled as well (the reader then
/// sees an error and returns).
pub fn abort_connection(s: &std::net::TcpStream) {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::System::IO::CancelIoEx;
    let _ = s.shutdown(std::net::Shutdown::Both);
    // SAFETY: a socket is a kernel file handle; it is live for the call, and cancelling its
    // pending I/O only makes the blocked call return an error.
    unsafe {
        let _ = CancelIoEx(
            windows::Win32::Foundation::HANDLE(s.as_raw_socket() as *mut core::ffi::c_void),
            None,
        );
    }
}

/// This PC's host name as the network knows it (case kept), for Pilox Remote's status pill;
/// empty when Windows does not say. Never logged.
pub fn computer_name() -> String {
    use windows::core::PWSTR;
    use windows::Win32::System::SystemInformation::{
        ComputerNamePhysicalDnsHostname, GetComputerNameExW,
    };
    // A DNS host label is at most 63 characters; 256 leaves room for any configured name.
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is a live, writable buffer of `len` UTF-16 units for the call; on success
    // Windows writes `len` units (without the terminator) and sets `len` to that count.
    let ok = unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if ok.is_err() {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
}

#[cfg(test)]
mod adapter_tests {
    use super::*;

    fn ad(name: &str, desc: &str, if_type: u32, gateway: bool, ip: [u8; 4]) -> Adapter {
        Adapter {
            id: format!("{{{name}}}"),
            name: name.to_owned(),
            description: desc.to_owned(),
            if_type,
            gateway,
            ipv4: Some(Ipv4Addr::from(ip)),
            category: Some(Category::Private),
        }
    }

    #[test]
    fn virtual_and_unusable_adapters_drop_out() {
        let list = vec![
            ad(
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter",
                6,
                false,
                [172, 20, 0, 1],
            ),
            ad(
                "Ethernet 3",
                "TAP-Windows Adapter V9",
                6,
                true,
                [10, 8, 0, 2],
            ),
            ad("Tailscale", "Tailscale Tunnel", 53, false, [100, 64, 0, 1]),
            ad("Loopback", "Software Loopback", 24, false, [127, 0, 0, 1]),
            ad("Ethernet 2", "Realtek PCIe", 6, false, [169, 254, 3, 4]),
            ad("Corp", "WAN Miniport", 23, true, [10, 1, 0, 9]),
            ad("Teredo", "Microsoft Teredo", 131, false, [10, 2, 0, 1]),
            ad("ProtonVPN", "Wintun Userspace", 6, true, [10, 2, 0, 2]),
            ad("Docker", "Docker NAT", 6, false, [10, 3, 0, 2]),
            ad(
                "VMware Network Adapter VMnet8",
                "x",
                6,
                false,
                [192, 168, 80, 1],
            ),
            ad(
                "Ethernet 4",
                "VirtualBox Host-Only",
                6,
                false,
                [192, 168, 56, 1],
            ),
            ad("ZT", "ZeroTier Virtual Port", 6, false, [10, 147, 0, 1]),
            ad("wg0", "WireGuard Tunnel", 6, false, [10, 66, 0, 1]),
            ad(
                "Wi-Fi",
                "Intel Laptop Wi-Fi 6E",
                71,
                true,
                [192, 168, 1, 20],
            ),
        ];
        let ranked = rank_adapters(list);
        assert_eq!(ranked.len(), 1, "{ranked:?}");
        assert_eq!(
            ranked[0].name, "Wi-Fi",
            "a laptop's Wi-Fi is not a TAP adapter"
        );
    }

    #[test]
    fn gateway_and_kind_rank_first() {
        let list = vec![
            ad("USB", "Phone tether", 1, false, [192, 168, 42, 5]),
            ad("Ethernet", "Intel I219", 6, false, [10, 0, 0, 7]),
            ad("Wi-Fi", "Intel AX211", 71, true, [192, 168, 1, 20]),
            ad("Ethernet 5", "USB-C dock", 6, true, [192, 168, 1, 21]),
        ];
        let names: Vec<_> = rank_adapters(list).into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["Wi-Fi", "Ethernet 5", "Ethernet", "USB"]);
        let many = (0..40)
            .map(|i| ad("e", "x", 6, true, [192, 168, 1, i + 2]))
            .collect();
        assert_eq!(rank_adapters(many).len(), MAX_ADAPTERS);
    }

    #[test]
    fn a_saved_adapter_wins_while_present() {
        let ranked = vec![
            ad("Wi-Fi", "a", 71, true, [192, 168, 1, 20]),
            ad("Ethernet", "b", 6, true, [192, 168, 1, 21]),
        ];
        assert_eq!(pick_adapter(&ranked, "auto"), Some(0));
        assert_eq!(pick_adapter(&ranked, ""), Some(0));
        assert_eq!(pick_adapter(&ranked, "{ETHERNET}"), Some(1));
        assert_eq!(pick_adapter(&ranked, "Ethernet"), Some(1));
        assert_eq!(
            pick_adapter(&ranked, "{gone}"),
            Some(0),
            "falls back to auto"
        );
        assert_eq!(pick_adapter(&[], "auto"), None);
        assert_eq!(ranked[0].kind(), AdapterKind::WiFi);
        assert_eq!(ranked[1].kind(), AdapterKind::Ethernet);
    }

    #[test]
    fn guids_print_like_adapter_names() {
        let g = windows::core::GUID::from_u128(0x6b29fc40_ca47_1067_b31d_00dd010662da);
        assert_eq!(guid_text(&g), "{6B29FC40-CA47-1067-B31D-00DD010662DA}");
    }

    #[test]
    fn the_adapter_list_reads() {
        // Read-only; whatever this PC has, nothing virtual survives the ranking.
        for a in lan_adapters() {
            assert!(!is_virtual(&a) && a.ipv4.is_some_and(usable_lan));
        }
    }
}
