use std::net::Ipv4Addr as Ip;

// Documentation addresses are only fixtures, never default settings.
#[cfg(test)]
pub const EXAMPLE: Profile = Profile {
    address: Ip::new(192, 0, 2, 20),
    prefix: 24,
    alternate: Ip::new(192, 0, 2, 2),
    main: Ip::new(192, 0, 2, 1),
};
#[cfg(test)]
pub const STATIC_IP: Ip = EXAMPLE.address;
#[cfg(test)]
pub const PREFIX: u8 = EXAMPLE.prefix;
#[cfg(test)]
pub const GW_ALT: Ip = EXAMPLE.alternate;
#[cfg(test)]
pub const GW_MAIN: Ip = EXAMPLE.main;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub address: Ip,
    pub prefix: u8,
    pub main: Ip,
    pub alternate: Ip,
}

impl Profile {
    pub fn mask(self) -> Ip {
        Ip::from(
            u32::MAX
                .checked_shl(32u32.saturating_sub(self.prefix as u32))
                .unwrap_or(0),
        )
    }

    pub fn valid(self) -> bool {
        if !(1..=30).contains(&self.prefix)
            || self.main == self.alternate
            || self.address == self.main
            || self.address == self.alternate
        {
            return false;
        }
        let mask = u32::from(self.mask());
        let network = u32::from(self.address) & mask;
        [self.address, self.main, self.alternate]
            .into_iter()
            .all(|ip| {
                let n = u32::from(ip);
                !matches!(ip.octets()[0], 0 | 127 | 224..=255)
                    && !ip.is_link_local()
                    && n & mask == network
                    && n != network
                    && n != (network | !mask)
            })
    }

    pub fn parse(address: &str, prefix: &str, main: &str, alternate: &str) -> Option<Self> {
        let p = Self {
            address: address.parse().ok()?,
            prefix: prefix.parse().ok()?,
            main: main.parse().ok()?,
            alternate: alternate.parse().ok()?,
        };
        p.valid().then_some(p)
    }
}

pub const PING_TARGET: Ip = Ip::new(223, 5, 5, 5);

#[derive(Clone, Debug, Default)]
pub struct Adapter {
    pub guid: String,
    pub index: u32,
    pub name: String,
    pub desc: String,
    pub up: bool,
    pub wired: bool,
    pub dhcp: bool,
    pub addresses: Vec<(Ip, u8)>,
    pub gateways: Vec<Ip>,
    pub dns: Vec<Ip>,
    pub automatic_dns: Option<bool>,
}

impl Adapter {
    pub fn noisy(&self) -> bool {
        let s = format!("{} {}", self.name, self.desc).to_lowercase();
        [
            "本地连接*",
            "内核调试器",
            "kernel debugger",
            "wi-fi direct",
            "wifi direct",
            "bluetooth",
            "蓝牙",
            "wan miniport",
            "teredo",
            "isatap",
            "npcap",
            "loopback",
            "vmware",
            "hyper-v",
            "vethernet",
            "wintun",
            "tap-windows",
            "vpn",
            "docker",
            "virtualbox",
        ]
        .iter()
        .any(|tag| s.contains(tag))
    }
    pub fn ip(&self) -> Option<Ip> {
        self.addresses.first().map(|a| a.0)
    }
    pub fn gateway(&self) -> Option<Ip> {
        self.gateways.first().copied()
    }
    pub fn mode(&self, profile: Option<Profile>) -> Option<Mode> {
        if self.dhcp {
            return Some(Mode::Dhcp);
        }
        let p = profile?;
        match self.gateway()? {
            ip if ip == p.alternate => Some(Mode::Alternate),
            ip if ip == p.main => Some(Mode::Main),
            _ => None,
        }
    }
}

pub fn select<'a>(list: &'a [Adapter], guid: &str, all: bool) -> Option<&'a Adapter> {
    let visible = list.iter().filter(|a| all || !a.noisy());
    if guid.is_empty() {
        visible.min_by_key(|a| {
            (
                !a.up,
                all && a.noisy(),
                a.gateway().is_none(),
                a.ip().is_none(),
                !a.wired,
                &a.name,
            )
        })
    } else {
        // A missing pinned adapter must never redirect a write to another one.
        list.iter().find(|a| a.guid == guid && (all || !a.noisy()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Alternate,
    Main,
    Dhcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Static {
        profile: Profile,
        gateway: Ip,
        dns: Ip,
    },
    Dhcp,
}

impl Plan {
    pub fn new(mode: Mode, follow: bool, profile: Option<Profile>) -> Option<Self> {
        if mode == Mode::Dhcp {
            return Some(Self::Dhcp);
        }
        let profile = profile.filter(|p| p.valid())?;
        let gateway = if mode == Mode::Main {
            profile.main
        } else {
            profile.alternate
        };
        Some(Self::Static {
            profile,
            gateway,
            dns: if follow { gateway } else { profile.main },
        })
    }
    pub fn matches_address(self, a: &Adapter) -> bool {
        match self {
            Self::Dhcp => a.dhcp,
            Self::Static {
                profile, gateway, ..
            } => {
                !a.dhcp
                    && a.addresses.contains(&(profile.address, profile.prefix))
                    && a.gateway() == Some(gateway)
            }
        }
    }
    pub fn matches(self, a: &Adapter) -> bool {
        self.matches_address(a)
            && match self {
                Self::Dhcp => a.automatic_dns == Some(true),
                Self::Static { dns, .. } => {
                    a.dns.first() == Some(&dns) && a.automatic_dns == Some(false)
                }
            }
    }
    // Carry the confirmed, typed profile across UAC. Never re-read a mutable
    // config file or pass an arbitrary netsh argument to the elevated helper.
    pub fn key(self) -> String {
        match self {
            Self::Dhcp => "dhcp".into(),
            Self::Static {
                profile: p,
                gateway,
                dns,
            } => {
                let mode = if gateway == p.main {
                    "main"
                } else if dns == p.alternate {
                    "follow"
                } else {
                    "alt"
                };
                format!(
                    "{mode},{},{},{},{}",
                    p.address, p.prefix, p.main, p.alternate
                )
            }
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        if s == "dhcp" {
            return Some(Self::Dhcp);
        }
        let mut parts = s.split(',');
        let key = parts.next()?;
        let p = Profile::parse(parts.next()?, parts.next()?, parts.next()?, parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        let mode = match key {
            "main" => Mode::Main,
            "alt" | "follow" => Mode::Alternate,
            _ => return None,
        };
        Self::new(mode, key == "follow", Some(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plans_round_trip_and_keep_fixed_dns() {
        for mode in [Mode::Main, Mode::Alternate, Mode::Dhcp] {
            for follow in [false, true] {
                let p = Plan::new(mode, follow, Some(EXAMPLE)).unwrap();
                assert_eq!(Plan::parse(&p.key()), Some(p));
                if let Plan::Static { gateway, dns, .. } = p {
                    assert_eq!(gateway, if mode == Mode::Main { GW_MAIN } else { GW_ALT });
                    assert_eq!(dns, if follow { gateway } else { GW_MAIN });
                } else {
                    assert_eq!(mode, Mode::Dhcp)
                }
            }
        }
        assert_eq!(Plan::parse("other"), None);
    }
    #[test]
    fn reject_missing_or_invalid_addresses() {
        assert!(Plan::new(Mode::Main, false, None).is_none());
        assert_eq!(Plan::new(Mode::Dhcp, false, None), Some(Plan::Dhcp));
        for s in [
            "alt,192.0.2.20,24,192.0.2.1,192.0.2.255",
            "alt,192.0.2.20,24,192.0.2.1,192.0.2.0",
            "main,192.0.2.20,24,192.0.2.1,192.0.2.1",
            "main,192.0.2.20,24,192.0.2.20,192.0.2.2",
            "main,192.0.2.20,24,192.0.2.1,198.51.100.2",
            "main,192.0.2.20,32,192.0.2.1,192.0.2.2",
            "main,127.0.0.3,24,127.0.0.1,127.0.0.2",
            "alt,192.0.2.20,24,192.0.2.1,192.0.2.2,extra",
            "follow,invalid",
        ] {
            assert!(Plan::parse(s).is_none(), "{s}");
        }
    }
    #[test]
    fn selection_is_stable() {
        let list = [
            Adapter {
                guid: "vpn".into(),
                name: "VPN".into(),
                up: true,
                ..Default::default()
            },
            Adapter {
                guid: "wifi".into(),
                name: "WLAN".into(),
                up: true,
                ..Default::default()
            },
        ];
        assert_eq!(select(&list, "", false).unwrap().guid, "wifi");
        assert!(select(&list, "gone", true).is_none());
        assert!(select(&list, "vpn", false).is_none());
        assert!(select(&list, "vpn", true).is_some());
    }
    #[test]
    fn prefer_online_wired_with_route_unless_pinned() {
        let wifi = Adapter {
            guid: "wifi".into(),
            name: "WLAN".into(),
            up: true,
            gateways: vec![GW_MAIN],
            addresses: vec![(STATIC_IP, 24)],
            ..Default::default()
        };
        let wired = Adapter {
            guid: "lan".into(),
            name: "以太网".into(),
            wired: true,
            ..wifi.clone()
        };
        let mut list = [wifi, wired];
        for _ in 0..2 {
            assert_eq!(select(&list, "", false).unwrap().guid, "lan");
            assert_eq!(select(&list, "wifi", false).unwrap().guid, "wifi");
            list.swap(0, 1);
        }
        list[1].up = false;
        assert_eq!(select(&list, "", false).unwrap().guid, "wifi");
        list[1].up = true;
        list[1].gateways.clear();
        assert_eq!(select(&list, "", false).unwrap().guid, "wifi");
    }

    #[test]
    fn verify_mode_prefix_and_dns_independently() {
        let mut a = Adapter {
            gateways: vec![GW_ALT],
            addresses: vec![(STATIC_IP, 24)],
            dns: vec![GW_MAIN],
            automatic_dns: Some(false),
            ..Default::default()
        };
        let plan = Plan::new(Mode::Alternate, false, Some(EXAMPLE)).unwrap();
        assert_eq!(a.mode(Some(EXAMPLE)), Some(Mode::Alternate));
        assert!(plan.matches(&a));
        assert!(!Plan::new(Mode::Alternate, true, Some(EXAMPLE))
            .unwrap()
            .matches(&a));
        a.addresses[0].1 = 16;
        assert!(!plan.matches(&a));
        a.dhcp = true;
        assert_eq!(a.mode(Some(EXAMPLE)), Some(Mode::Dhcp));
        assert!(!Plan::Dhcp.matches(&a));
        a.automatic_dns = Some(true);
        assert!(Plan::Dhcp.matches(&a));
    }
}
