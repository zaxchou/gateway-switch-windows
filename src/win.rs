use crate::{settings::Settings, state::*};
use std::{
    ffi::CStr,
    io,
    mem::size_of,
    net::{Ipv4Addr as Ip, UdpSocket},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::{
        IpDadStateDuplicate, IpDadStateTentative, AF_INET, SOCKADDR_IN, SOCKET_ADDRESS,
    },
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe fn name(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

unsafe fn ipv4(s: SOCKET_ADDRESS) -> Option<Ip> {
    if s.lpSockaddr.is_null()
        || s.iSockaddrLength < size_of::<SOCKADDR_IN>() as i32
        || (*s.lpSockaddr).sa_family != AF_INET
    {
        return None;
    }
    let ip = Ip::from(
        (*s.lpSockaddr.cast::<SOCKADDR_IN>())
            .sin_addr
            .S_un
            .S_addr
            .to_ne_bytes(),
    );
    (!ip.is_unspecified()).then_some(ip)
}

pub fn adapters() -> io::Result<Vec<Adapter>> {
    let mut bytes = 15 * 1024;
    for _ in 0..4 {
        // GetAdaptersAddresses writes a linked list and all strings into this aligned buffer.
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
        let mut ptr = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut list = Vec::new();
        unsafe {
            match GetAdaptersAddresses(
                AF_INET.into(),
                GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST,
                null(),
                ptr,
                &mut bytes,
            ) {
                ERROR_BUFFER_OVERFLOW => continue,
                ERROR_NO_DATA => return Ok(list),
                ERROR_SUCCESS => (),
                code => return Err(io::Error::from_raw_os_error(code as i32)),
            }
            while let Some(raw) = ptr.as_ref() {
                ptr = raw.Next;
                if !matches!(raw.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
                    || raw.AdapterName.is_null()
                {
                    continue;
                }
                let guid = CStr::from_ptr(raw.AdapterName.cast())
                    .to_string_lossy()
                    .to_uppercase();
                let mut a = Adapter {
                    index: raw.Anonymous1.Anonymous.IfIndex,
                    name: name(raw.FriendlyName),
                    desc: name(raw.Description),
                    wired: raw.IfType == IF_TYPE_ETHERNET_CSMACD,
                    up: raw.OperStatus == IfOperStatusUp,
                    dhcp: raw.Anonymous2.Flags & IP_ADAPTER_DHCP_ENABLED != 0,
                    automatic_dns: crate::registry::automatic_dns(&guid),
                    guid,
                    ..Default::default()
                };
                let mut addr = raw.FirstUnicastAddress;
                while let Some(u) = addr.as_ref() {
                    if let Some(ip) = ipv4(u.Address) {
                        if u.DadState != IpDadStateDuplicate && u.DadState != IpDadStateTentative {
                            a.addresses.push((ip, u.OnLinkPrefixLength));
                        }
                    }
                    addr = u.Next;
                }
                let mut gw = raw.FirstGatewayAddress;
                while let Some(g) = gw.as_ref() {
                    if let Some(ip) = ipv4(g.Address) {
                        a.gateways.push(ip)
                    }
                    gw = g.Next;
                }
                let mut dns = raw.FirstDnsServerAddress;
                while let Some(d) = dns.as_ref() {
                    if let Some(ip) = ipv4(d.Address) {
                        a.dns.push(ip)
                    }
                    dns = d.Next;
                }
                list.push(a);
            }
        }
        list.sort_by_key(|a| (!a.up, a.noisy(), a.name.clone()));
        return Ok(list);
    }
    Err(io::Error::from_raw_os_error(ERROR_BUFFER_OVERFLOW as i32))
}

#[derive(Clone, Copy, Default, Debug)]
pub enum Probe {
    #[default]
    Skipped,
    NoReply,
    Reply(u32),
}

pub fn ping(source: Ip, target: Ip) -> Probe {
    unsafe {
        let h = IcmpCreateFile();
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return Probe::Skipped;
        }
        let payload = [0u8; 16];
        let mut reply = [0u64; 128];
        let n = IcmpSendEcho2Ex(
            h,
            null_mut(),
            None,
            null(),
            u32::from_ne_bytes(source.octets()),
            u32::from_ne_bytes(target.octets()),
            payload.as_ptr().cast(),
            16,
            null(),
            reply.as_mut_ptr().cast(),
            1024,
            900,
        );
        IcmpCloseHandle(h);
        let result = &*reply.as_ptr().cast::<ICMP_ECHO_REPLY>();
        if n > 0 && result.Status == 0 {
            Probe::Reply(result.RoundTripTime)
        } else {
            Probe::NoReply
        }
    }
}

#[derive(Default, Debug)]
pub struct Snapshot {
    pub list: Vec<Adapter>,
    pub gateway: Probe,
    pub internet: Probe,
    pub outgoing: Option<Ip>,
}
pub fn read(c: &Settings) -> io::Result<Snapshot> {
    let list = adapters()?;
    let mut s = Snapshot {
        list,
        ..Default::default()
    };
    if let Some(a) = select(&s.list, &c.adapter, c.show_all).filter(|a| a.up) {
        if let Some(src) = a.ip() {
            if let Some(gw) = a.gateway() {
                s.gateway = ping(src, gw)
            }
            s.internet = ping(src, PING_TARGET);
        }
    }
    // UDP connect selects a route locally. This is not the public WAN address.
    if let Ok(sock) = UdpSocket::bind((Ip::UNSPECIFIED, 0)) {
        if sock.connect((PING_TARGET, 53)).is_ok() {
            if let Ok(std::net::SocketAddr::V4(addr)) = sock.local_addr() {
                s.outgoing = Some(*addr.ip())
            }
        }
    }
    Ok(s)
}
