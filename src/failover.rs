// Automatic writes are limited to the protected static profile.
use crate::state::*;
use std::net::Ipv4Addr;

pub const INTERVALS: [u32; 7] = [10, 15, 30, 60, 120, 180, 300];
pub const DEFAULT_INTERVAL: u32 = 30;
pub fn interval(seconds: u32) -> u32 {
    if INTERVALS.contains(&seconds) {
        seconds
    } else {
        DEFAULT_INTERVAL
    }
}

pub fn eligible(a: &Adapter, guid: &str, profile: Profile) -> bool {
    bound(a, guid, profile) && a.gateways == [profile.alternate]
}

pub fn on_main(a: &Adapter, guid: &str, profile: Profile) -> bool {
    bound(a, guid, profile)
        && a.gateways == [profile.main]
        && a.dns == [profile.main]
        && a.automatic_dns == Some(false)
}

fn bound(a: &Adapter, guid: &str, profile: Profile) -> bool {
    profile.valid()
        && !guid.is_empty()
        && a.guid == guid
        && a.index != 0
        && a.up
        && !a.dhcp
        && a.addresses == [(profile.address, profile.prefix)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Gateway,
    Forwarding,
    Dns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Standby,
    Healthy,
    Uncertain,
    MainDown,
    Fallback(Fault),
    Recovery(bool),
}

pub const REQUIRED: u8 = 3;

// A reply from the LAN address alone says nothing about upstream forwarding.
// The caller supplies a probe pinned to the alternate next hop.
pub fn recovery(
    a: &Adapter,
    guid: &str,
    profile: Profile,
    follow: bool,
    p: &impl Probes,
    via_alternate: impl FnOnce() -> Option<bool>,
) -> Check {
    if !on_main(a, guid, profile) {
        return Check::Standby;
    }
    let result = via_alternate().and_then(|ok| {
        if ok && follow {
            p.dns(profile.alternate)
        } else {
            Some(ok)
        }
    });
    result.map_or(Check::Uncertain, Check::Recovery)
}

pub trait Probes {
    fn ping(&self, target: Ipv4Addr) -> Option<bool>;
    fn dns(&self, server: Ipv4Addr) -> Option<bool>;
    fn retry_delay(&self);
}

// Bind every probe to the protected IPv4 address. Don't treat a blocked echo
// or a local failure to open a socket as evidence that the NAS has failed.
fn sample(p: &impl Probes, profile: Profile, follow: bool) -> Option<Result<(), Fault>> {
    let internet = p.ping(PING_TARGET)? || p.dns(Ipv4Addr::new(119, 29, 29, 29))?;
    if !internet {
        return Some(Err(if p.ping(profile.alternate)? {
            Fault::Forwarding
        } else {
            Fault::Gateway
        }));
    }
    if follow && !p.dns(profile.alternate)? {
        return Some(Err(Fault::Dns));
    }
    Some(Ok(()))
}

pub fn check(a: &Adapter, guid: &str, profile: Profile, p: &impl Probes) -> Check {
    if !eligible(a, guid, profile) {
        return Check::Standby;
    }
    let mut reason = Fault::Gateway;
    for attempt in 0..3 {
        if attempt != 0 {
            p.retry_delay()
        }
        match sample(p, profile, a.dns.first() == Some(&profile.alternate)) {
            Some(Ok(())) => return Check::Healthy,
            None => return Check::Uncertain,
            Some(Err(fault)) => reason = fault,
        }
    }
    // Confirm that the alternative is reachable on the LAN. For a DNS-only
    // failure require a working DNS server on the main router as well.
    if (reason != Fault::Dns && p.ping(profile.main) == Some(true))
        || p.dns(profile.main) == Some(true)
    {
        Check::Fallback(reason)
    } else {
        Check::MainDown
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::win::{self, Probe};
    use std::{io, net::UdpSocket, time::Duration};

    // Ask for a common A record, including on DNS proxies that do not handle
    // root NS queries. No user traffic or system resolver state is involved.
    const QUERY: &[u8] = b"\0\0\x01\0\0\x01\0\0\0\0\0\0\x07example\x03com\0\0\x01\0\x01";
    fn has_answer(id: [u8; 2], reply: &[u8]) -> bool {
        reply.len() > QUERY.len()
            && reply[..2] == id
            && reply[2] & 0x82 == 0x80
            && reply[3] & 15 == 0
            && reply[4..6] == [0, 1]
            && reply[6..8] != [0, 0]
            && reply[12..QUERY.len()].eq_ignore_ascii_case(&QUERY[12..])
    }

    fn query(socket: &UdpSocket, server: Ipv4Addr) -> io::Result<bool> {
        socket.connect((server, 53))?;
        let id = socket.local_addr()?.port().to_be_bytes();
        let mut request = [0; QUERY.len()];
        request.copy_from_slice(QUERY);
        request[..2].copy_from_slice(&id);
        socket.send(&request)?;
        let mut reply = [0u8; 512];
        let n = socket.recv(&mut reply)?;
        Ok(has_answer(id, &reply[..n]))
    }

    #[test]
    fn dns_requires_a_matching_successful_response() {
        let mut reply = QUERY.to_vec();
        reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
        reply[2] = 0x81;
        reply[7] = 1;
        assert!(has_answer([0, 0], &reply));
        assert!(!has_answer([0, 1], &reply));
        assert!(!has_answer([0, 0], &reply[..6]));
        reply[3] = 2;
        assert!(!has_answer([0, 0], &reply));
        reply[3] = 0;
        reply[7] = 0;
        assert!(!has_answer([0, 0], &reply));
    }

    struct Network(Ipv4Addr);
    impl Probes for Network {
        fn ping(&self, target: Ipv4Addr) -> Option<bool> {
            match win::ping(self.0, target) {
                Probe::Skipped => None,
                Probe::Reply(_) => Some(true),
                Probe::NoReply => Some(false),
            }
        }
        fn dns(&self, server: Ipv4Addr) -> Option<bool> {
            let socket = UdpSocket::bind((self.0, 0)).ok()?;
            socket
                .set_read_timeout(Some(Duration::from_millis(950)))
                .ok()?;
            match query(&socket, server) {
                Ok(answer) => Some(answer),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::HostUnreachable
                            | io::ErrorKind::NetworkUnreachable
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    Some(false)
                }
                Err(_) => None,
            }
        }
        fn retry_delay(&self) {
            std::thread::sleep(Duration::from_secs(1))
        }
    }

    pub fn poll(
        guid: &str,
        profile: Profile,
        returning: bool,
        follow: bool,
    ) -> (Check, Option<Adapter>) {
        let net = Network(profile.address);
        if !returning {
            return match win::watched_adapter(guid) {
                Ok(Some(a)) => (check(&a, guid, profile, &net), Some(a)),
                Ok(None) => (Check::Standby, None),
                Err(_) => (Check::Uncertain, None),
            };
        }
        // A recovery probe must still protect resolvers on every interface.
        let Ok(list) = win::adapters() else {
            return (Check::Uncertain, None);
        };
        let Some(a) = list.iter().find(|a| a.guid == guid) else {
            return (Check::Standby, None);
        };
        let result = if on_main(a, guid, profile) {
            recovery(a, guid, profile, follow, &net, || {
                // Don't divert a configured resolver or any on-link address.
                let dns = Ipv4Addr::new(119, 29, 29, 29);
                let mut failed = None;
                for target in [PING_TARGET, dns] {
                    if list.iter().any(|adapter| adapter.dns.contains(&target)) {
                        continue;
                    }
                    match win::via_alternate(a.index, profile, target, || {
                        if target == PING_TARGET {
                            net.ping(target)
                        } else {
                            net.dns(target)
                        }
                    }) {
                        Some(true) => return Some(true),
                        Some(false) => failed = Some(false),
                        None => (),
                    }
                }
                failed
            })
        } else {
            check(a, guid, profile, &net)
        };
        (result, Some(a.clone()))
    }
}
#[cfg(windows)]
pub use windows::poll;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    fn lan() -> Adapter {
        Adapter {
            guid: "wired".into(),
            index: 7,
            up: true,
            addresses: vec![(STATIC_IP, PREFIX)],
            gateways: vec![GW_ALT],
            dns: vec![GW_MAIN],
            ..Default::default()
        }
    }
    struct Fake {
        external: RefCell<VecDeque<Option<bool>>>,
        gateway: bool,
        secondary: bool,
        dns: bool,
        main: bool,
        retries: Cell<usize>,
    }
    impl Default for Fake {
        fn default() -> Self {
            Self {
                external: RefCell::default(),
                gateway: false,
                secondary: false,
                dns: false,
                main: true,
                retries: Cell::default(),
            }
        }
    }
    impl Probes for Fake {
        fn ping(&self, ip: Ipv4Addr) -> Option<bool> {
            match ip {
                PING_TARGET => self
                    .external
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(Some(false)),
                GW_ALT => Some(self.gateway),
                GW_MAIN => Some(self.main),
                _ => panic!("unexpected target"),
            }
        }
        fn dns(&self, ip: Ipv4Addr) -> Option<bool> {
            Some(match ip {
                GW_MAIN => self.main,
                GW_ALT => self.dns,
                _ => self.secondary,
            })
        }
        fn retry_delay(&self) {
            self.retries.set(self.retries.get() + 1)
        }
    }
    #[test]
    fn no_probes_outside_bound_static_profile() {
        let p = Fake::default();
        assert_eq!(check(&lan(), "other", EXAMPLE, &p), Check::Standby);
        for a in [
            Adapter { up: false, ..lan() },
            Adapter {
                dhcp: true,
                ..lan()
            },
            Adapter {
                gateways: vec![GW_MAIN],
                ..lan()
            },
            Adapter {
                gateways: vec![],
                ..lan()
            },
            Adapter {
                addresses: vec![(STATIC_IP, 16)],
                ..lan()
            },
            Adapter {
                addresses: vec![(STATIC_IP, PREFIX), (GW_MAIN, PREFIX)],
                ..lan()
            },
        ] {
            assert_eq!(check(&a, "wired", EXAMPLE, &p), Check::Standby)
        }
        assert_eq!(p.retries.get(), 0);
    }
    #[test]
    fn outage_rechecks_and_confirms_the_backup() {
        let mut p = Fake::default();
        assert_eq!(
            check(&lan(), "wired", EXAMPLE, &p),
            Check::Fallback(Fault::Gateway)
        );
        assert_eq!(p.retries.get(), 2);
        p.main = false;
        assert_eq!(check(&lan(), "wired", EXAMPLE, &p), Check::MainDown);
        p.gateway = true;
        p.main = true;
        assert_eq!(
            check(&lan(), "wired", EXAMPLE, &p),
            Check::Fallback(Fault::Forwarding)
        );
    }
    #[test]
    fn transient_outages_and_blocked_icmp_are_tolerated() {
        let mut p = Fake::default();
        p.external
            .borrow_mut()
            .extend([Some(false), Some(false), Some(true), None]);
        assert_eq!(check(&lan(), "wired", EXAMPLE, &p), Check::Healthy);
        assert_eq!(check(&lan(), "wired", EXAMPLE, &p), Check::Uncertain);
        p.secondary = true;
        assert_eq!(check(&lan(), "wired", EXAMPLE, &p), Check::Healthy);
    }
    #[test]
    fn dns_only_failure_requires_a_working_replacement() {
        let a = Adapter {
            dns: vec![GW_ALT],
            ..lan()
        };
        let mut p = Fake {
            secondary: true,
            ..Default::default()
        };
        assert_eq!(check(&a, "wired", EXAMPLE, &p), Check::Fallback(Fault::Dns));
        p.main = false;
        assert_eq!(check(&a, "wired", EXAMPLE, &p), Check::MainDown);
        p.dns = true;
        assert_eq!(check(&a, "wired", EXAMPLE, &p), Check::Healthy);
    }
    #[test]
    fn protection_tracks_the_saved_subnet_and_both_routers() {
        let profile =
            Profile::parse("198.51.100.70", "26", "198.51.100.65", "198.51.100.66").unwrap();
        let a = Adapter {
            addresses: vec![(profile.address, profile.prefix)],
            gateways: vec![profile.alternate],
            dns: vec![profile.main],
            ..lan()
        };
        struct Down(Profile);
        impl Probes for Down {
            fn ping(&self, target: Ipv4Addr) -> Option<bool> {
                assert!([PING_TARGET, self.0.alternate, self.0.main].contains(&target));
                Some(target == self.0.main)
            }
            fn dns(&self, _: Ipv4Addr) -> Option<bool> {
                Some(false)
            }
            fn retry_delay(&self) {}
        }
        assert_eq!(check(&a, "wired", EXAMPLE, &Down(profile)), Check::Standby);
        assert_eq!(
            check(&a, "wired", profile, &Down(profile)),
            Check::Fallback(Fault::Gateway)
        );
    }

    #[test]
    fn recovery_requires_the_verified_backup_and_an_independent_path() {
        let mut a = Adapter {
            gateways: vec![GW_MAIN],
            automatic_dns: Some(false),
            ..lan()
        };
        let p = Fake {
            gateway: true,
            main: true,
            secondary: true,
            ..Default::default()
        };
        let probe = |a: &Adapter, follow, via| recovery(a, "wired", EXAMPLE, follow, &p, || via);
        assert_eq!(probe(&a, false, None), Check::Uncertain);
        assert_eq!(probe(&a, false, Some(false)), Check::Recovery(false));
        assert_eq!(probe(&a, false, Some(true)), Check::Recovery(true));
        assert_eq!(probe(&a, true, Some(true)), Check::Recovery(false));
        let good = Fake {
            dns: true,
            ..Default::default()
        };
        assert_eq!(
            recovery(&a, "wired", EXAMPLE, true, &good, || Some(true)),
            Check::Recovery(true)
        );
        a.dns.push(GW_ALT);
        assert_eq!(
            recovery(&a, "wired", EXAMPLE, false, &good, || panic!()),
            Check::Standby
        );
        assert_eq!(
            recovery(&lan(), "wired", EXAMPLE, false, &good, || panic!()),
            Check::Standby
        );
        assert_eq!(check(&lan(), "wired", EXAMPLE, &p), Check::Healthy);
        assert_eq!(REQUIRED, 3);
    }

    #[test]
    fn invalid_intervals_are_bounded() {
        assert_eq!(interval(0), 30);
        assert_eq!(interval(u32::MAX), 30);
        for s in INTERVALS {
            assert_eq!(interval(s), s)
        }
    }
}
