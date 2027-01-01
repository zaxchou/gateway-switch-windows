#![cfg(windows)]
use std::{
    fs,
    os::windows::io::AsRawHandle,
    process::{Child, Command},
    ptr::null,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{System::Threading::WaitForInputIdle, UI::WindowsAndMessaging::*};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
#[track_caller]
fn until(mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(10), "GUI timeout");
        sleep(Duration::from_millis(100))
    }
}

#[test]
#[ignore = "requires an interactive Windows session without a running Gateway Switch instance"]
fn tray_and_settings() {
    let path = std::env::temp_dir().join(format!("gateway-gui-{}", std::process::id()));
    let dir = path.join("GatewaySwitch");
    fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    fs::write(&settings, br#"{"dns_follow_gateway":true}"#).unwrap();
    let class: Vec<_> = "GatewaySwitchNative".encode_utf16().chain([0]).collect();
    unsafe {
        assert!(
            FindWindowW(class.as_ptr(), null()).is_null(),
            "Close Gateway Switch before running"
        );
        let exe = std::env::var_os("GATEWAY_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_gateway-switch").into());
        let launch = |in_tray: bool| {
            let app = Process(
                Command::new(&exe)
                    .env("LOCALAPPDATA", &path)
                    .spawn()
                    .unwrap(),
            );
            let mut h = std::ptr::null_mut();
            until(|| {
                h = FindWindowW(class.as_ptr(), null());
                !h.is_null()
            });
            // A just-created top-level window is always initially hidden.
            // Check after initialization, once the GUI is waiting for input.
            assert_eq!(WaitForInputIdle(app.0.as_raw_handle(), 10000), 0);
            assert_eq!(IsWindowVisible(h) == 0, in_tray);
            if in_tray {
                assert_ne!(PostMessageW(h, WM_APP + 1, 0, WM_LBUTTONUP as isize), 0);
                until(|| IsWindowVisible(h) != 0);
            }
            (app, h)
        };
        let (mut app, h) = launch(true);
        let mut pid = 0;
        let ui_thread = GetWindowThreadProcessId(h, &mut pid);
        assert_eq!(pid, app.0.id());
        let post = |m, w, l| assert_ne!(PostMessageW(h, m, w, l), 0);
        // Click using the actual client dimensions, including DPI scaling.
        let mut rect = std::mem::zeroed();
        assert_ne!(GetClientRect(h, &mut rect), 0);
        let click = |x: i32, y: i32| {
            let pos = ((x * rect.right / 792) | ((y * rect.bottom / 504) << 16)) as isize;
            post(WM_LBUTTONDOWN, 1, pos);
            post(WM_LBUTTONUP, 0, pos);
        };
        let config =
            || serde_json::from_slice::<serde_json::Value>(&fs::read(&settings).unwrap()).unwrap();
        // The queued second click must use the new tab, even before the next paint.
        click(65, 313);
        click(610, 398);
        until(|| config()["dark"] == false);
        assert_eq!(config()["dns_follow_gateway"], true);
        // Tab to the Light option, select Dark and return to Light by keyboard.
        for _ in 0..13 {
            post(WM_KEYDOWN, 9, 0);
        }
        post(WM_KEYDOWN, 13, 0);
        until(|| config()["dark"] == true);
        post(WM_KEYDOWN, 37, 0);
        post(WM_KEYDOWN, 32, 0);
        until(|| config()["dark"] == false);
        // Check the native popup itself, including cancellation and both choices.
        let menu_open = || {
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..std::mem::zeroed()
            };
            GetGUIThreadInfo(ui_thread, &mut info) != 0 && info.flags & GUI_INMENUMODE != 0
        };
        // Opening and cancelling the startup selector never changes login settings.
        click(725, 232);
        until(menu_open);
        post(WM_KEYDOWN, 35, 0);
        // Reopening must rebuild the discarded page before the next click.
        click(731, 450);
        until(|| config()["show_all"] == false);
        post(WM_KEYDOWN, 27, 0);
        until(|| !menu_open());
        let language_menu = || {
            click(725, 450);
            until(menu_open);
        };
        language_menu();
        // Reopening must rebuild the discarded page before the next click.
        click(731, 450);
        until(|| config()["show_all"] == false);
        post(WM_KEYDOWN, 27, 0);
        until(|| !menu_open());
        assert_eq!(config()["english"], false);
        for (key, expected) in [(35, true), (36, false)] {
            language_menu();
            post(WM_KEYDOWN, key, 0); // End / Home
            post(WM_KEYDOWN, 13, 0);
            until(|| config()["english"] == expected);
            until(|| !menu_open());
        }
        click(70, 172);
        assert_eq!(config()["watch_seconds"], 30);
        click(730, 284);
        until(menu_open);
        post(WM_KEYDOWN, 36, 0);
        post(WM_KEYDOWN, 13, 0);
        until(|| config()["watch_seconds"] == 10);
        assert_eq!(config()["watch_guid"], "");
        // Save a documentation-only profile. No Apply action is sent.
        click(65, 270);
        let mut dialog = std::ptr::null_mut();
        until(|| {
            let title: Vec<_> = "地址设置 · Gateway Switch"
                .encode_utf16()
                .chain([0])
                .collect();
            dialog = FindWindowW(null(), title.as_ptr());
            !dialog.is_null()
                && dialog != h
                && GetWindow(dialog, GW_OWNER) == h
                && !GetDlgItem(dialog, 301).is_null()
        });
        for (id, value) in [
            (301, "198.51.100.70"),
            (302, "26"),
            (303, "198.51.100.65"),
            (304, "198.51.100.66"),
        ] {
            let value: Vec<_> = value.encode_utf16().chain([0]).collect();
            assert_ne!(SetDlgItemTextW(dialog, id, value.as_ptr()), 0);
        }
        assert_ne!(PostMessageW(dialog, WM_COMMAND, IDOK as usize, 0), 0);
        until(|| config()["profiles"].is_object() && config()["adapter"] != "");
        let c = config();
        let profile = &c["profiles"][c["adapter"].as_str().unwrap()];
        assert_eq!(profile["prefix"], 26);
        assert_eq!(profile["alternate"], "198.51.100.66");
        assert_eq!(c["watch_guid"], "");
        click(65, 270);
        until(|| {
            let title: Vec<_> = "地址设置 · Gateway Switch"
                .encode_utf16()
                .chain([0])
                .collect();
            dialog = FindWindowW(null(), title.as_ptr());
            !dialog.is_null()
                && dialog != h
                && GetWindow(dialog, GW_OWNER) == h
                && !GetDlgItem(dialog, 301).is_null()
        });
        assert_ne!(PostMessageW(dialog, WM_COMMAND, IDCANCEL as usize, 0), 0);
        until(|| IsWindow(dialog) == 0);
        assert_eq!(config(), c);
        // On an already elevated desktop, exercise both entry points without
        // prompting for UAC, registering a task or activating a real monitor.
        if windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 {
            let cancel_setup = |has_secondary: bool| {
                let mut popup = std::ptr::null_mut();
                until(|| {
                    popup = GetLastActivePopup(h);
                    !popup.is_null()
                        && popup != h
                        && IsWindowVisible(popup) != 0
                        && !GetDlgItem(popup, 207).is_null()
                });
                let mut label = [0u16; 80];
                let n = GetDlgItemTextW(popup, IDOK, label.as_mut_ptr(), 80);
                assert_eq!(
                    String::from_utf16_lossy(&label[..n as usize]),
                    "开启回退和自启"
                );
                assert_eq!(IsWindowVisible(GetDlgItem(popup, 208)) != 0, has_secondary);
                assert_ne!(PostMessageW(popup, WM_COMMAND, IDCANCEL as usize, 0), 0);
                until(|| IsWindow(popup) == 0);
                assert_eq!(config(), c);
            };
            click(65, 313);
            click(725, 232);
            until(menu_open);
            post(WM_KEYDOWN, 35, 0); // Administrator
            post(WM_KEYDOWN, 13, 0);
            cancel_setup(false);
            click(70, 172);
            click(730, 232);
            cancel_setup(true);
        }
        click(62, 215);
        click(731, 346);
        until(|| config()["auto_refresh"] == false);
        click(60, 129);
        click(731, 450);
        until(|| config()["show_all"] == true);
        post(WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
        until(|| IsIconic(h) != 0);
        post(WM_SYSCOMMAND, SC_RESTORE as usize, 0);
        until(|| IsIconic(h) == 0);
        post(WM_CLOSE, 0, 0);
        until(|| IsWindowVisible(h) == 0);
        post(WM_APP + 1, 0, WM_LBUTTONUP as isize);
        until(|| IsWindowVisible(h) != 0);
        // Reopening must rebuild the discarded page before the next click.
        click(731, 450);
        until(|| config()["show_all"] == false);
        post(WM_KEYDOWN, 27, 0);
        until(|| IsWindowVisible(h) == 0);
        let mut second = Process(
            Command::new(&exe)
                .env("LOCALAPPDATA", &path)
                .spawn()
                .unwrap(),
        );
        until(|| second.0.try_wait().unwrap().is_some());
        until(|| IsWindowVisible(h) != 0);
        click(65, 342);
        click(730, 346);
        until(|| config()["check_updates"] == true);
        assert_eq!(config()["auto_install"], false);
        click(730, 450);
        until(|| config()["preview_updates"] == false);
        click(730, 346);
        until(|| config()["check_updates"] == false);
        // Turning the preference off affects the next launch, not this window.
        click(65, 313);
        assert_eq!(config()["hidden"], true);
        click(730, 284);
        until(|| config()["hidden"] == false);
        assert_ne!(IsWindowVisible(h), 0);
        post(WM_APP + 7, 6, 0);
        until(|| app.0.try_wait().unwrap().is_some());
        assert!(app.0.wait().unwrap().success());
        let (mut visible, h) = launch(false);
        assert_ne!(PostMessageW(h, WM_APP + 7, 31, 0), 0);
        until(|| config()["hidden"] == true);
        assert_ne!(IsWindowVisible(h), 0);
        assert_ne!(PostMessageW(h, WM_APP + 7, 6, 0), 0);
        until(|| visible.0.try_wait().unwrap().is_some());
        let (mut tray, h) = launch(true);
        assert_ne!(PostMessageW(h, WM_APP + 7, 6, 0), 0);
        until(|| tray.0.try_wait().unwrap().is_some());
    }
    fs::remove_file(settings).unwrap();
    fs::remove_dir(dir).unwrap();
    fs::remove_dir(path).unwrap();
}
