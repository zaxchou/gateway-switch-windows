use crate::win::wide;
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::*, System::Registry::*};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP: &str = "GatewaySwitchNative";

// REG_SZ can have multiple trailing NULs. Only the returned UTF-16 content
// tells us whether the value is empty. Keep a missing value distinct from errors.
fn read_string(root: HKEY, key: &str, value: &str) -> Result<Option<String>, u32> {
    let key = wide(key);
    let value = wide(value);
    let mut buf = vec![0u16; 256];
    for _ in 0..4 {
        let mut size = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match rc {
            ERROR_SUCCESS => {
                if !size.is_multiple_of(2) {
                    return Err(ERROR_INVALID_DATA);
                }
                let data = &buf[..size as usize / 2];
                let end = data.iter().position(|c| *c == 0).unwrap_or(data.len());
                let text = String::from_utf16(&data[..end]).map_err(|_| ERROR_INVALID_DATA)?;
                return Ok(Some(text.trim().to_owned()));
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA if size <= 65536 => buf.resize((size as usize).div_ceil(2) + 1, 0),
            other => return Err(other),
        }
    }
    Err(ERROR_MORE_DATA)
}

fn dns_is_automatic(root: HKEY, key: &str) -> Option<bool> {
    read_string(root, key, "NameServer")
        .ok()
        .map(|s| s.is_none_or(|s| s.is_empty()))
}

pub fn automatic_dns(guid: &str) -> Option<bool> {
    let key = format!(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{guid}");
    dns_is_automatic(HKEY_LOCAL_MACHINE, &key)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Login {
    Off,
    On,
    Admin,
    Repair,
    Stale,
    Unknown,
}

fn login_state(key: &str, exe: &str) -> Login {
    match read_string(HKEY_CURRENT_USER, key, APP) {
        Ok(None) => Login::Off,
        Ok(Some(cmd)) => {
            let path = cmd
                .strip_prefix('"')
                .and_then(|p| p.strip_suffix('"'))
                .unwrap_or(&cmd);
            if path.eq_ignore_ascii_case(exe) {
                Login::On
            } else {
                Login::Stale
            }
        }
        Err(_) => Login::Unknown,
    }
}

pub fn login() -> Login {
    let Ok(exe) = std::env::current_exe() else {
        return Login::Unknown;
    };
    exe.to_str()
        .map_or(Login::Unknown, |exe| login_state(RUN, exe))
}

fn set_at(key: &str, exe: &str, enabled: bool) -> std::io::Result<()> {
    let key = wide(key);
    let name = wide(APP);
    let rc = if enabled {
        let cmd = wide(&format!("\"{exe}\""));
        if cmd.len() > 260 {
            return Err(std::io::Error::other("Startup path too long"));
        }
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                cmd.as_ptr().cast(),
                (cmd.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if rc == ERROR_SUCCESS || (!enabled && rc == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(rc as i32))
    }
}

pub fn set_login(enabled: bool) -> std::io::Result<()> {
    let path = std::env::current_exe()?;
    set_at(
        RUN,
        path.to_str()
            .ok_or_else(|| std::io::Error::other("Invalid startup path"))?,
        enabled,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Adapter, Plan};

    // Use a per-test HKCU key, never the network or sign-in keys.
    struct TestKey(String);
    impl TestKey {
        fn new(name: &str) -> Self {
            Self(format!(
                r"Software\GatewaySwitchTest-{}-{name}",
                std::process::id()
            ))
        }
        fn set(&self, value: &str, data: &[u16], kind: u32) {
            let rc = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    wide(&self.0).as_ptr(),
                    wide(value).as_ptr(),
                    kind,
                    if data.is_empty() {
                        std::ptr::null()
                    } else {
                        data.as_ptr().cast()
                    },
                    std::mem::size_of_val(data) as u32,
                )
            };
            assert_eq!(rc, ERROR_SUCCESS, "{value} {data:?}");
        }
    }
    impl Drop for TestKey {
        fn drop(&mut self) {
            unsafe {
                RegDeleteKeyW(HKEY_CURRENT_USER, wide(&self.0).as_ptr());
            }
        }
    }

    #[test]
    fn dhcp_readback_uses_registry_content() {
        let key = TestKey::new("dns");
        key.set("Other", &[0], REG_SZ);
        let read = || dns_is_automatic(HKEY_CURRENT_USER, &key.0);
        assert_eq!(read(), Some(true));
        for (data, automatic) in [
            (vec![], true),
            (vec![0], true),
            (vec![0, 0], true),
            (wide("  \t "), true),
            (wide("1"), false),
            (wide("192.0.2.1"), false),
            (wide(&"203.0.113.8 ".repeat(50)), false),
        ] {
            key.set("NameServer", &data, REG_SZ);
            let a = Adapter {
                dhcp: true,
                automatic_dns: read(),
                ..Default::default()
            };
            assert_eq!(a.automatic_dns, Some(automatic), "{data:?}");
            assert_eq!(Plan::Dhcp.matches(&a), automatic);
        }
        key.set("NameServer", &[0, 0], REG_DWORD);
        assert_eq!(read(), None);
    }

    #[test]
    fn moved_executable_can_repair_sign_in() {
        let key = TestKey::new("login");
        let exe = r"C:\测试 目录\gateway-switch.exe";
        assert_eq!(login_state(&key.0, exe), Login::Off);
        set_at(&key.0, r"C:\Old\gateway-switch.exe", true).unwrap();
        assert_eq!(login_state(&key.0, exe), Login::Stale);
        set_at(&key.0, exe, true).unwrap();
        assert_eq!(login_state(&key.0, exe), Login::On);
        assert_eq!(
            read_string(HKEY_CURRENT_USER, &key.0, APP)
                .unwrap()
                .unwrap(),
            format!("\"{exe}\"")
        );
        set_at(&key.0, exe, false).unwrap();
        set_at(&key.0, exe, false).unwrap();
        assert_eq!(login_state(&key.0, exe), Login::Off);
    }
}
