use crate::state::*;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(i32)]
pub enum Failure {
    Changed = 10,
    Address,
    Dns,
    Conflict,
    #[cfg(windows)]
    Unverified,
    #[cfg(windows)]
    Denied,
    #[cfg(windows)]
    Launch,
    #[cfg(windows)]
    RolledBack,
    #[cfg(windows)]
    ChangedAfterAddress,
}

fn preflight(list: &[Adapter], guid: &str, index: u32, plan: Plan) -> Result<(), Failure> {
    if index == 0 || guid.is_empty() || !list.iter().any(|a| a.index == index && a.guid == guid) {
        return Err(Failure::Changed);
    }
    if let Plan::Static { profile, .. } = plan {
        if list
            .iter()
            .any(|a| a.guid != guid && a.addresses.iter().any(|(ip, _)| *ip == profile.address))
        {
            return Err(Failure::Conflict);
        }
    }
    Ok(())
}

fn commands(index: u32, plan: Plan) -> [Vec<String>; 2] {
    let cmd = |part: &str| {
        ["interface", "ipv4", "set", part]
            .map(String::from)
            .into_iter()
            .chain([format!("name={index}")])
            .collect::<Vec<_>>()
    };
    let mut addr = cmd("address");
    let mut dns = cmd("dnsservers");
    match plan {
        Plan::Dhcp => {
            addr.push("source=dhcp".into());
            dns.push("source=dhcp".into());
        }
        Plan::Static {
            profile,
            gateway,
            dns: server,
        } => {
            addr.extend([
                "source=static".into(),
                format!("address={}", profile.address),
                format!("mask={}", profile.mask()),
                format!("gateway={gateway}"),
            ]);
            dns.extend([
                "source=static".into(),
                format!("address={server}"),
                "validate=no".into(),
            ]);
        }
    }
    [addr, dns]
}

fn execute(
    index: u32,
    plan: Plan,
    mut same_adapter: impl FnMut() -> bool,
    mut run: impl FnMut(&[String]) -> bool,
) -> Result<(), Failure> {
    let [addr, dns] = commands(index, plan);
    if !same_adapter() {
        return Err(Failure::Changed);
    }
    if !run(&addr) {
        return Err(Failure::Address);
    }
    if !same_adapter() {
        return Err(Failure::Changed);
    }
    if !run(&dns) {
        return Err(Failure::Dns);
    }
    Ok(())
}

#[cfg(windows)]
pub use windows::*;
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::win::{adapters, wide};
    use std::{
        ffi::OsString,
        mem::{size_of, zeroed},
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            process::CommandExt,
        },
        path::PathBuf,
        process::{Command, Stdio},
        ptr::null,
        thread::sleep,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::*,
        System::{Com::*, SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::Shell::*,
    };

    fn netsh(args: &[String]) -> bool {
        let mut path = [0u16; 512];
        let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), 512) } as usize;
        if n == 0 || n >= path.len() {
            return false;
        }
        let dir = PathBuf::from(OsString::from_wide(&path[..n]));
        let Ok(mut child) = Command::new(dir.join("netsh.exe"))
            .current_dir(dir)
            .creation_flags(CREATE_NO_WINDOW)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if start.elapsed() < Duration::from_secs(30) => {
                    sleep(Duration::from_millis(80))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    fn find(guid: &str, index: u32) -> Option<Adapter> {
        adapters()
            .ok()?
            .into_iter()
            .find(|a| a.index == index && a.guid == guid)
    }

    // netsh can return before Windows has published the new route or finished
    // checking the address. Wait briefly before the DNS step, never retarget.
    fn route_ready(old: &Adapter, gateway: std::net::Ipv4Addr, dns: std::net::Ipv4Addr) -> bool {
        for attempt in 0..=10 {
            if attempt != 0 {
                sleep(Duration::from_millis(200));
            }
            let Some(a) = find(&old.guid, old.index) else {
                return false;
            };
            if !a.up
                || a.dhcp
                || (!a.addresses.is_empty() && a.addresses != old.addresses)
                || (!a.gateways.is_empty() && a.gateways != old.gateways && a.gateways != [gateway])
                || (!a.dns.is_empty() && a.dns != old.dns && a.dns != [dns])
            {
                return false;
            }
            if a.addresses == old.addresses && a.gateways == [gateway] {
                return true;
            }
        }
        false
    }

    pub fn helper(guid: &str, index: u32, plan: Plan) -> Result<(), Failure> {
        apply_plan(guid, index, plan, None)
    }

    fn fallback(a: &Adapter, profile: Profile) -> Result<(), Failure> {
        apply_plan(
            &a.guid,
            a.index,
            Plan::new(Mode::Main, false, Some(profile)).ok_or(Failure::Changed)?,
            Some(a),
        )
    }

    pub fn automatic(a: &Adapter, plan: Plan) -> Result<(), Failure> {
        let Plan::Static {
            profile,
            gateway,
            dns,
        } = plan
        else {
            return Err(Failure::Changed);
        };
        let result = apply_plan(&a.guid, a.index, plan, Some(a));
        if gateway == profile.main {
            return result;
        }

        // Verify the actual path once the ordinary default route has taken over.
        // A partial write or a failed health check should not strand the PC.
        if result.is_ok()
            && crate::failover::poll(&a.guid, profile, false, false).0
                == crate::failover::Check::Healthy
        {
            return Ok(());
        }
        // Never undo another actor's change if the preflight stopped us
        // before our address command ran.
        if !matches!(
            result,
            Ok(()) | Err(Failure::Dns | Failure::ChangedAfterAddress | Failure::Unverified)
        ) {
            return result;
        }
        if let Some(current) = find(&a.guid, a.index).filter(|c| {
            crate::failover::eligible(c, &a.guid, profile)
                && c.automatic_dns == Some(false)
                && (c.dns == a.dns || c.dns == [dns])
        }) {
            fallback(&current, profile)?;
            return Err(Failure::RolledBack);
        }
        result.and(Err(Failure::Unverified))
    }

    fn apply_plan(
        guid: &str,
        index: u32,
        plan: Plan,
        automatic: Option<&Adapter>,
    ) -> Result<(), Failure> {
        if unsafe { IsUserAnAdmin() } == 0 {
            return Err(Failure::Denied);
        }
        preflight(
            &adapters().map_err(|_| Failure::Changed)?,
            guid,
            index,
            plan,
        )?;
        let mut first = true;
        let mut wrote_address = false;
        execute(
            index,
            plan,
            || {
                if let Some(old) = automatic {
                    let Plan::Static {
                        profile,
                        gateway,
                        dns,
                    } = plan
                    else {
                        return false;
                    };
                    if !first {
                        wrote_address = true;
                        return route_ready(old, gateway, dns);
                    }
                    first = false;
                    return find(guid, index).is_some_and(|current| {
                        let from_expected = if gateway == profile.main {
                            crate::failover::eligible(&current, &old.guid, profile)
                        } else {
                            crate::failover::on_main(&current, &old.guid, profile)
                        };
                        from_expected
                            && current.dns == old.dns
                            && current.automatic_dns == old.automatic_dns
                    });
                }
                find(guid, index).is_some()
            },
            netsh,
        )
        .map_err(|e| {
            if e == Failure::Changed && wrote_address {
                Failure::ChangedAfterAddress
            } else {
                e
            }
        })?;
        for _ in 0..20 {
            if find(guid, index).is_some_and(|a| {
                if let (
                    Some(_),
                    Plan::Static {
                        profile,
                        gateway,
                        dns,
                    },
                ) = (automatic, plan)
                {
                    return if gateway == profile.main {
                        crate::failover::on_main(&a, guid, profile)
                    } else {
                        crate::failover::eligible(&a, guid, profile)
                            && a.dns == [dns]
                            && a.automatic_dns == Some(false)
                    };
                }
                plan.matches(&a)
            }) {
                return Ok(());
            }
            sleep(Duration::from_millis(250));
        }
        Err(Failure::Unverified)
    }

    // Only the adapter identity and a validated numeric plan cross the UAC boundary.
    pub fn request(a: &Adapter, plan: Plan) -> Result<(), Failure> {
        if unsafe { IsUserAnAdmin() } != 0 {
            return helper(&a.guid, a.index, plan);
        }
        if !a
            .guid
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '{' | '}' | '-'))
        {
            return Err(Failure::Changed);
        }
        let exe = std::env::current_exe().map_err(|_| Failure::Launch)?;
        let file: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
        let args = wide(&format!("--apply {} {} {}", a.guid, a.index, plan.key()));
        let verb = wide("runas");
        unsafe {
            let initialized = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
                lpVerb: verb.as_ptr(),
                lpFile: file.as_ptr(),
                lpParameters: args.as_ptr(),
                ..zeroed()
            };
            let ok = ShellExecuteExW(&mut info);
            let error = GetLastError();
            if initialized {
                CoUninitialize()
            }
            if ok == 0 || info.hProcess.is_null() {
                return Err(if error == ERROR_CANCELLED {
                    Failure::Denied
                } else {
                    Failure::Launch
                });
            }
            let mut code = 0;
            let done = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
                && GetExitCodeProcess(info.hProcess, &mut code) != 0;
            CloseHandle(info.hProcess);
            if !done {
                return Err(Failure::Launch);
            }
            if code == 0 {
                return Ok(());
            }
            Err([
                Failure::Changed,
                Failure::Address,
                Failure::Dns,
                Failure::Conflict,
                Failure::Unverified,
                Failure::Denied,
            ]
            .into_iter()
            .find(|f| *f as u32 == code)
            .unwrap_or(Failure::Launch))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_local_address_conflict_but_allow_dhcp() {
        let list = [
            Adapter {
                index: 7,
                guid: "a".into(),
                ..Default::default()
            },
            Adapter {
                index: 9,
                guid: "b".into(),
                addresses: vec![(STATIC_IP, 24)],
                ..Default::default()
            },
        ];
        let p = Plan::new(Mode::Main, false, Some(EXAMPLE)).unwrap();
        assert_eq!(preflight(&list, "a", 7, p), Err(Failure::Conflict));
        assert_eq!(preflight(&list, "a", 9, p), Err(Failure::Changed));
        assert!(preflight(&list, "b", 9, p).is_ok());
        assert!(preflight(&list, "a", 7, Plan::Dhcp).is_ok());
    }
    #[test]
    fn stop_after_address_error() {
        let mut calls = 0;
        let result = execute(
            12,
            Plan::Dhcp,
            || true,
            |_| {
                calls += 1;
                false
            },
        );
        assert_eq!(result, Err(Failure::Address));
        assert_eq!(calls, 1);
    }
    #[test]
    fn never_write_to_replaced_adapter() {
        let mut checks = 0;
        let mut calls = 0;
        assert_eq!(
            execute(
                1,
                Plan::Dhcp,
                || {
                    checks += 1;
                    checks == 1
                },
                |_| {
                    calls += 1;
                    true
                }
            ),
            Err(Failure::Changed)
        );
        assert_eq!(calls, 1);
        assert_eq!(
            execute(1, Plan::Dhcp, || false, |_| panic!()),
            Err(Failure::Changed)
        );
    }
    #[test]
    fn configured_mask_and_dns_reach_both_commands() {
        let plan = Plan::parse("follow,198.51.100.70,26,198.51.100.65,198.51.100.66").unwrap();
        let [addr, dns] = commands(9, plan);
        assert_eq!(
            &addr[6..],
            [
                "address=198.51.100.70",
                "mask=255.255.255.192",
                "gateway=198.51.100.66"
            ]
        );
        assert_eq!(dns[6], "address=198.51.100.66");
    }
    #[test]
    fn command_contract() {
        let [addr, dns] = commands(7, Plan::new(Mode::Alternate, false, Some(EXAMPLE)).unwrap());
        assert_eq!(addr.join(" "),"interface ipv4 set address name=7 source=static address=192.0.2.20 mask=255.255.255.0 gateway=192.0.2.2");
        assert_eq!(
            dns.join(" "),
            "interface ipv4 set dnsservers name=7 source=static address=192.0.2.1 validate=no"
        );
        for args in commands(42, Plan::Dhcp) {
            assert_eq!(&args[4..], ["name=42", "source=dhcp"])
        }
        assert_eq!(
            execute(1, Plan::Dhcp, || true, |args| args[3] == "address"),
            Err(Failure::Dns)
        );
    }
}
