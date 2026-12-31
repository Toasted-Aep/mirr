//! This PC's addresses on the network, and what has to happen when they change.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

/// One network adapter that Windows lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapter {
    /// Windows' id for it, `{...}`.
    pub id: String,
    pub mac: Option<[u8; 6]>,
    /// Usable IPv4 addresses. Empty while it isn't connected.
    pub ipv4: Vec<Ipv4Addr>,
    /// It leads on to other networks, as a real Wi-Fi or cable does and a
    /// virtual machine's adapter doesn't.
    pub gateway: bool,
    /// A network card or something that looks like one, not a VPN tunnel.
    pub card: bool,
    /// Windows prefers the lower one.
    pub metric: u32,
}

#[cfg(windows)]
pub fn adapters() -> Vec<Adapter> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{IpDadStatePreferred, AF_INET, AF_UNSPEC, SOCKADDR_IN};
    const ETHERNET: u32 = 6;
    const WIFI: u32 = 71;

    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    // u64s, because the list has to be aligned
    let mut list: Vec<u64> = Vec::new();
    let mut size = 32 * 1024u32;
    loop {
        list.resize((size as usize).div_ceil(8), 0);
        let first = list.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        match unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(first), &mut size) } {
            0 => break,
            111 if (size as usize) > list.len() * 8 => {} // it needs more room, and says how much
            _ => return Vec::new(),
        }
    }

    let mut found = Vec::new();
    let mut next = list.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while let Some(a) = unsafe { next.as_ref() } {
        next = a.Next;
        let mut ipv4 = Vec::new();
        let mut address = a.FirstUnicastAddress;
        while let Some(u) = unsafe { address.as_ref() } {
            address = u.Next;
            let Some(socket) = (unsafe { u.Address.lpSockaddr.as_ref() }) else { continue };
            if a.OperStatus == IfOperStatusUp && u.DadState == IpDadStatePreferred && socket.sa_family == AF_INET {
                let v4 = unsafe { &*(u.Address.lpSockaddr as *const SOCKADDR_IN) };
                let ip = Ipv4Addr::from(unsafe { v4.sin_addr.S_un.S_addr }.to_ne_bytes());
                if !ip.is_loopback() {
                    ipv4.push(ip);
                }
            }
        }
        found.push(Adapter {
            id: unsafe { a.AdapterName.to_string() }.unwrap_or_default(),
            mac: (a.PhysicalAddressLength == 6).then(|| a.PhysicalAddress[..6].try_into().unwrap()),
            ipv4,
            gateway: !a.FirstGatewayAddress.is_null(),
            card: matches!(a.IfType, ETHERNET | WIFI),
            metric: a.Ipv4Metric,
        });
    }
    found
}

#[cfg(not(windows))]
pub fn adapters() -> Vec<Adapter> {
    let list = local_ip_address::list_afinet_netifas().unwrap_or_default();
    list.into_iter()
        .filter_map(|(id, ip)| match ip {
            IpAddr::V4(ip) if !ip.is_loopback() => Some(Adapter { id, ipv4: vec![ip], card: true, ..Default::default() }),
            _ => None,
        })
        .collect()
}

/// Every address a phone could reach this PC at, sorted.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut all: Vec<_> = adapters().into_iter().flat_map(|a| a.ipv4).collect();
    all.sort();
    all.dedup();
    all
}

/// The adapter that connects this PC to the home's network.
fn main_of(adapters: &[Adapter]) -> Option<(&Adapter, Ipv4Addr)> {
    adapters
        .iter()
        .filter_map(|a| {
            // Windows gives itself a 169.254 address where nobody hands one out
            let ip = a.ipv4.iter().find(|ip| !ip.is_link_local()).or(a.ipv4.first())?;
            Some((a, *ip))
        })
        .min_by_key(|(a, ip)| (ip.is_link_local(), !a.gateway, !a.card, a.metric))
}

/// The one address to show or to give out when only one will do.
pub fn main_address() -> Option<Ipv4Addr> {
    main_of(&adapters()).map(|(_, ip)| ip)
}

/// Windows' id of the adapter that `main_address` belongs to.
pub fn main_adapter() -> Option<String> {
    main_of(&adapters()).map(|(a, _)| a.id.clone())
}

/// The address under which that device can reach this PC. Sends nothing.
pub fn address_towards(device: IpAddr) -> Option<Ipv4Addr> {
    let there = || {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect(SocketAddr::new(device, 9)).ok()?;
        match socket.local_addr().ok()?.ip() {
            IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
            _ => None,
        }
    };
    there().or_else(main_address)
}

/// Keep what Mirr announces true: after another Wi-Fi, a cable, waking up, or
/// a network that came only after the start.
pub fn watch(app: tauri::AppHandle) {
    let mut known = addresses();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3));
        let now = addresses();
        if now != known {
            println!("[network] addresses changed: {known:?} -> {now:?}");
            known = now;
            crate::discovery::network_changed();
            crate::airplay2::network_changed();
        }
        crate::names::avoid_clash(&app);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(ip: &str, gateway: bool, card: bool, metric: u32) -> Adapter {
        Adapter { id: ip.into(), mac: None, ipv4: vec![ip.parse().unwrap()], gateway, card, metric }
    }

    fn pick(adapters: &[Adapter]) -> String {
        main_of(adapters).map(|(_, ip)| ip.to_string()).unwrap_or_default()
    }

    #[test]
    fn the_home_network_wins_over_virtual_adapters() {
        // VirtualBox and VMware look like cards but lead nowhere
        let virtualbox = adapter("192.168.56.1", false, true, 25);
        let vmware = adapter("192.168.80.1", false, true, 35);
        assert_eq!(pick(&[virtualbox.clone(), vmware.clone(), adapter("10.0.0.7", true, true, 50)]), "10.0.0.7");
        // an iPhone's hotspot, beside adapters that aren't connected to anything
        let unused = adapter("169.254.10.20", false, true, 5);
        assert_eq!(pick(&[unused.clone(), virtualbox.clone(), adapter("172.20.10.3", true, true, 55)]), "172.20.10.3");
        // a VPN takes all traffic, but phones aren't in it
        assert_eq!(pick(&[adapter("10.8.0.2", true, false, 5), adapter("192.168.1.20", true, true, 45)]), "192.168.1.20");
        // cable and Wi-Fi: the one that Windows prefers
        assert_eq!(pick(&[adapter("192.168.1.30", true, true, 45), adapter("192.168.1.31", true, true, 25)]), "192.168.1.31");
        // better than nothing
        assert_eq!(pick(&[unused.clone()]), "169.254.10.20");
        assert_eq!(pick(&[unused, virtualbox]), "192.168.56.1");
        assert_eq!(pick(&[]), "");
    }

    #[test]
    fn this_pc_has_adapters() {
        let list = adapters();
        assert!(!list.is_empty());
        assert!(addresses().iter().all(|ip| !ip.is_loopback()));
        if let Some(ip) = main_address() {
            assert!(addresses().contains(&ip));
            assert!(list.iter().any(|a| Some(a.id.clone()) == main_adapter()));
            assert_eq!(address_towards(ip.into()), Some(ip));
        }
    }
}
