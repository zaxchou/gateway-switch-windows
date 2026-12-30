use super::*;
use crate::failover::{self, Check, Fault};
use std::os::windows::ffi::OsStrExt;

pub(super) const TIMER: usize = 2;
pub(super) const TAB: usize = 4;

// Elevate at opt-in or manual launch, never in response to an outage.
// The sign-in task already has an elevated interactive token.
pub(super) unsafe fn elevate(minimized: bool) -> bool {
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let Ok(sid) = startup::user_sid() else {
        return false;
    };
    let verb = wide("runas");
    let args = wide(&format!(
        "--watch-ui {} {sid} {}",
        std::process::id(),
        if minimized { "--minimized" } else { "" }
    ));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: path.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..zeroed()
    };
    let initialized = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
    let started = ShellExecuteExW(&mut info) != 0;
    if initialized {
        CoUninitialize()
    }
    started
}

pub(super) unsafe fn wait_for_previous() -> Result<bool, ()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--watch-ui") {
        return Ok(false);
    }
    if let Some(pid) = args.next().and_then(|pid| pid.parse::<u32>().ok()) {
        let parent = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !parent.is_null() {
            WaitForSingleObject(parent, 5000);
            CloseHandle(parent);
        }
    }
    if args.next().ok_or(())? != startup::user_sid().map_err(|_| ())? {
        return Err(());
    }
    Ok(true)
}

#[derive(Default)]
pub(super) struct Watch {
    generation: u64,
    checking: bool,
    pub(super) last: Option<Check>,
    automatic: bool,
    cooldown: Option<Instant>,
    pub(super) notice: Option<String>,
}

impl Watch {
    pub(super) fn invalidate(&mut self) {
        self.generation += 1;
        self.checking = false;
        self.last = None;
        self.cooldown = None;
    }
}

impl App {
    pub(super) unsafe fn schedule(&mut self, h: HWND) {
        KillTimer(h, TIMER);
        self.watch.invalidate();
        if self.c.watch_guid.is_empty() {
            return;
        }
        if IsUserAnAdmin() == 0 || SetTimer(h, TIMER, self.c.watch_seconds * 1000, None) == 0 {
            self.c.watch_guid.clear();
            self.c.watch_name.clear();
            alert(
                h,
                self.c.text(
                    "未能启动自动回退，本次运行不监测。",
                    "Failover unavailable for this session.",
                ),
            );
        }
    }

    pub(super) fn check_gateway(&mut self, h: HWND) {
        if self.busy
            || self.watch.checking
            || self.c.watch_guid.is_empty()
            || self.watch.cooldown.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        self.watch.cooldown = None;
        let id = self.watch.generation;
        let guid = self.c.watch_guid.clone();
        let Some(profile) = self.c.profile(&guid) else {
            return;
        };
        self.watch.checking = true;
        self.spawn(h, move || {
            let (result, adapter) = failover::poll(&guid, profile);
            Event::Checked(id, Instant::now(), result, adapter)
        });
    }

    pub(super) fn checked(
        &mut self,
        id: u64,
        time: Instant,
        check: Check,
        adapter: Option<Adapter>,
    ) -> Option<(Adapter, Profile)> {
        if id != self.watch.generation || self.c.watch_guid.is_empty() || self.busy {
            return None;
        }
        self.watch.checking = false;
        // Never commit an old result after a modal dialog or sleep.
        if time.elapsed() > Duration::from_secs(5) {
            return None;
        }
        let tr = |z, e| self.c.text(z, e);
        let changed = self.watch.last != Some(check);
        match check {
            Check::Fallback(reason) => {
                let profile = self.c.profile(&self.c.watch_guid)?;
                let a = adapter.filter(|a| failover::eligible(a, &self.c.watch_guid, profile))?;
                let cause = match reason {
                    Fault::Gateway => tr("旁路网关无响应", "Gateway unreachable"),
                    Fault::Forwarding => tr("外网探测失败", "Internet probes failed"),
                    Fault::Dns => tr("旁路 DNS 无响应", "DNS unavailable"),
                };
                self.record(format!(
                    "{} · {cause} · {} → {}",
                    a.name, profile.alternate, profile.main
                ));
                self.invalidate_read();
                self.busy = true;
                self.watch.automatic = true;
                self.watch.last = Some(check);
                return Some((a, profile));
            }
            Check::MainDown if changed => self.record(
                tr(
                    "主路由未通过检查，保留现有配置",
                    "Main router unavailable. Keeping current settings.",
                )
                .into(),
            ),
            Check::Uncertain if changed => self.record(
                tr(
                    "无法完成探测，保留现有配置",
                    "Probe unavailable. Keeping current settings.",
                )
                .into(),
            ),
            _ => (),
        }
        self.watch.last = Some(check);
        None
    }

    pub(super) fn finish_automatic(&mut self, success: bool, msg: &str) -> bool {
        if !std::mem::take(&mut self.watch.automatic) {
            return false;
        }
        let text = if success {
            format!(
                "{} · {}",
                self.c.watch_name,
                self.c.text("已自动回退至主路由", "Switched to main router")
            )
        } else {
            // A failed write must not create a rapid retry loop.
            self.watch.last = None;
            self.watch.cooldown = Some(Instant::now() + Duration::from_secs(300));
            format!("{} · {msg}", self.c.text("自动回退失败", "Failover failed"))
        };
        self.record(text.clone());
        self.watch.notice = Some(text);
        true
    }

    pub(super) fn watch_status(&self) -> &'static str {
        let tr = |z, e| self.c.text(z, e);
        if self.c.watch_guid.is_empty() {
            return tr("未开启", "Off");
        }
        if self.watch.automatic {
            return tr("正在回退", "Switching");
        }
        if self.watch.cooldown.is_some_and(|t| Instant::now() < t) {
            return tr("回退失败，稍后重试", "Retry paused");
        }
        if self.watch.checking {
            return tr("正在检测", "Checking");
        }
        match self.watch.last {
            None => tr("等待检测", "Waiting"),
            Some(Check::Healthy) => tr("连接正常", "Healthy"),
            Some(Check::Uncertain) => tr("检测未完成", "Inconclusive"),
            Some(Check::Standby) => tr("待命 · 等待旁路网关", "Standby · waiting for alternate"),
            Some(Check::MainDown) => tr("主路由不可用", "Backup unavailable"),
            Some(Check::Fallback(_)) => tr("已回退", "Switched"),
        }
    }

    pub(super) unsafe fn toggle_watch(&mut self, h: HWND) -> bool {
        let mut next = self.c.clone();
        let enabling = next.watch_guid.is_empty();
        let tr = |z, e| self.c.text(z, e);
        if enabling {
            let Some(a) = self.current() else {
                alert(
                    h,
                    tr(
                        "请先在「切换网关」选择网卡。",
                        "Choose an adapter on the Switch page first.",
                    ),
                );
                return true;
            };
            let Some(profile) = self.c.profile(&a.guid) else {
                alert(
                    h,
                    tr(
                        "请先为这张网卡设置地址。",
                        "Set up this adapter in Addresses first.",
                    ),
                );
                return true;
            };
            let msg=format!("{}   ·   #{}\n{}/{}    {} → {}\n\n{}",a.name,a.index,profile.address,profile.prefix,profile.alternate,profile.main,
                tr("仅保护这张网卡。连续检测失败且主路由可用时，将自动切换网关和 DNS，不会自动切回。\n\n请用当前账户授权。可在「偏好设置」选择「管理员启动」，以后登录无需再次确认。是否开启？",
                   "Protect only this adapter. After repeated failures, switch the gateway and DNS to the available main router. No automatic switch back.\n\nApprove with your own account. Choose Administrator in Preferences to skip prompts at sign-in. Enable failover?"));
            if MessageBoxW(
                h,
                wide(&msg).as_ptr(),
                wide("Gateway Switch").as_ptr(),
                MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
            ) != IDYES
            {
                return true;
            }
            next.watch_guid.clone_from(&a.guid);
            next.watch_name.clone_from(&a.name);
        } else {
            self.login = startup::status(true);
            if matches!(self.login, Login::Admin | Login::Repair | Login::Unknown) {
                let msg = tr(
                    "关闭自动回退也会移除本程序的管理员启动任务。确认关闭？",
                    "Turning off failover also removes the administrator sign-in task. Continue?",
                );
                if MessageBoxW(
                    h,
                    wide(msg).as_ptr(),
                    wide("Gateway Switch").as_ptr(),
                    MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
                ) != IDYES
                {
                    return true;
                }
                if let Err(e) = startup::remove_admin() {
                    alert(
                        h,
                        &format!(
                            "{}\n{e}",
                            tr(
                                "无法确认任务是否已移除，请检查任务计划程序。监测将关闭。",
                                "Check Task Scheduler for a remaining task. Monitoring will stop."
                            )
                        ),
                    );
                }
                self.login = startup::status(false);
            }
            next.watch_guid.clear();
            next.watch_name.clear();
        }
        if let Err(e) = next.save(&self.path) {
            alert(h, &e.to_string());
            return true;
        }
        if enabling && IsUserAnAdmin() == 0 {
            if elevate(false) {
                return false;
            }
            if let Err(e) = self.c.save(&self.path) {
                alert(h, &e.to_string())
            }
            alert(
                h,
                tr(
                    "未获管理员授权，自动回退未开启。",
                    "Failover is off. Administrator approval was not granted.",
                ),
            );
            return true;
        }
        self.c = next;
        self.schedule(h);
        true
    }
}

pub(super) unsafe fn notify(tray: &NOTIFYICONDATAW, msg: &str) {
    let mut info = *tray;
    info.uFlags = NIF_INFO;
    info.dwInfoFlags = NIIF_INFO;
    for (d, s) in info
        .szInfoTitle
        .iter_mut()
        .zip("Gateway Switch".encode_utf16())
    {
        *d = s
    }
    for (d, s) in info.szInfo[..255].iter_mut().zip(msg.encode_utf16()) {
        *d = s
    }
    Shell_NotifyIconW(NIM_MODIFY, &info);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_bound_failures_start_a_single_automatic_write() {
        let mut c = Settings::default();
        c.watch_guid = "wired".into();
        c.profiles.insert("wired".into(), EXAMPLE);
        let mut app = App::new(c, PathBuf::new());
        let a = Adapter {
            guid: "wired".into(),
            index: 7,
            up: true,
            addresses: vec![(STATIC_IP, PREFIX)],
            gateways: vec![GW_ALT],
            ..Default::default()
        };
        let failure = Check::Fallback(Fault::Gateway);
        app.watch.invalidate();
        let now = Instant::now();
        assert!(app.checked(0, now, failure, Some(a.clone())).is_none());
        assert!(app
            .checked(1, now - Duration::from_secs(6), failure, Some(a.clone()))
            .is_none());
        assert!(app
            .checked(1, now, failure, Some(Adapter::default()))
            .is_none());
        assert!(!app.busy);
        let candidate = app.checked(1, now, failure, Some(a.clone())).unwrap();
        assert_eq!(candidate.0.guid, "wired");
        assert!(app.busy && app.watch.automatic);
        assert!(app.checked(1, now, failure, Some(a)).is_none());
        assert!(app.finish_automatic(false, "test error"));
        assert!(app.watch.cooldown.unwrap() > now);
        assert!(app.watch.notice.as_ref().unwrap().contains("test error"));
        assert!(!app.finish_automatic(true, ""));
    }
}
