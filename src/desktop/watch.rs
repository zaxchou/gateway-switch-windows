use super::*;
use crate::failover::{self, Check, Fault};
use std::os::windows::ffi::OsStrExt;

pub(super) const TIMER: usize = 2;
pub(super) const TAB: usize = 4;

// Elevate at opt-in or manual launch, never in response to an outage.
// The sign-in task already has an elevated interactive token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protection {
    WithStartup,
    Only,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Launch {
    Normal,
    Resume,
    Minimized,
    Setup {
        guid: String,
        from_preferences: bool,
    },
}

impl Launch {
    fn argument(&self) -> Option<String> {
        match self {
            Self::Resume => Some(String::new()),
            Self::Minimized => Some("--minimized".into()),
            Self::Setup {
                guid,
                from_preferences,
            } if !guid.is_empty()
                && guid
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() || b"{}-".contains(&c)) =>
            {
                let action = if *from_preferences {
                    "--setup-login"
                } else {
                    "--setup-watch"
                };
                Some(format!("{action} {guid}"))
            }
            _ => None,
        }
    }

    fn parse(args: &[String]) -> Result<Self, ()> {
        match args {
            [] => Ok(Self::Resume),
            [arg] if arg == "--minimized" => Ok(Self::Minimized),
            [action, guid] if matches!(action.as_str(), "--setup-login" | "--setup-watch") => {
                let setup = Self::Setup {
                    guid: guid.clone(),
                    from_preferences: action == "--setup-login",
                };
                setup.argument().ok_or(())?;
                Ok(setup)
            }
            _ => Err(()),
        }
    }
}

pub(super) unsafe fn elevate(launch: &Launch) -> bool {
    let Some(argument) = launch.argument() else {
        return false;
    };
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
        argument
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

pub(super) unsafe fn wait_for_previous() -> Result<Launch, ()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--watch-ui") {
        return Ok(Launch::Normal);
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
    if IsUserAnAdmin() == 0 {
        return Err(());
    }
    Launch::parse(&args.collect::<Vec<_>>())
}

#[derive(Default)]
pub(super) struct Watch {
    generation: u64,
    checking: bool,
    pub(super) last: Option<Check>,
    automatic: Option<Mode>,
    successes: u8,
    retry_return: Option<Instant>,
    cooldown: Option<Instant>,
    pub(super) notice: Option<String>,
}

impl Watch {
    pub(super) fn invalidate(&mut self) {
        self.generation += 1;
        self.checking = false;
        self.last = None;
        self.successes = 0;
    }
}

impl Settings {
    pub(super) fn failback_prompt(&self) -> Option<String> {
        let p = self.profile(&self.watch_guid)?;
        let Plan::Static { gateway, dns, .. } =
            Plan::new(Mode::Alternate, self.follow(&self.watch_guid), Some(p))?
        else {
            return None;
        };
        let main = p.main;
        let name = &self.watch_name;
        Some(if self.english {
            format!("{name}\nOn failure     Main router    {main}\nOn recovery     Alternate gateway    {gateway}\nDNS after return     {dns}\n\nOnly after automatic failover, return when 3 consecutive internet checks through the alternate succeed. A manual switch cancels the pending return.\n\nChecks briefly add a host route for one public probe. Switching may interrupt connections.")
        } else {
            format!("{name}\n故障时回退到主路由　{main}\n恢复后切回旁路网关　{gateway}\n切回后的 DNS　　　    {dns}\n\n仅在自动回退后，旁路连续 3 轮联网成功才会切回。\n手动切换会取消本次自动切回。\n\n检测会为单个公网探测地址临时添加系统路由。\n切换可能中断现有连接。")
        })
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
            self.c.auto_return = false;
            self.c.pending_return = None;
            self.c.alert(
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
        let returning = self.may_return();
        let follow = self.c.follow(&guid);
        self.watch.checking = true;
        self.spawn(h, move || {
            let (result, adapter) = failover::poll(&guid, profile, returning, follow);
            Event::Checked(id, Instant::now(), result, adapter)
        });
    }

    fn may_return(&self) -> bool {
        self.pending() && !self.watch.retry_return.is_some_and(|t| Instant::now() < t)
    }

    pub(super) fn protecting_gateway(&self) -> bool {
        self.watch.checking || self.watch.automatic.is_some() || self.pending()
    }

    fn pending(&self) -> bool {
        self.c.auto_return
            && self.c.pending_return.as_ref().is_some_and(|r| {
                r.guid == self.c.watch_guid && self.c.profile(&r.guid) == Some(r.profile)
            })
    }

    fn set_pending(&mut self, active: bool) {
        let next = if active && self.c.auto_return {
            self.c
                .profile(&self.c.watch_guid)
                .map(|profile| crate::settings::PendingReturn {
                    guid: self.c.watch_guid.clone(),
                    profile,
                })
        } else {
            None
        };
        self.watch.successes = 0;
        if next == self.c.pending_return {
            return;
        }
        self.c.pending_return = next;
        if let Err(e) = self.c.save(&self.path) {
            self.record(format!(
                "{} · {e}",
                self.c
                    .text("切回状态未保存", "Could not save failback state")
            ));
        }
    }

    // A manual switch takes precedence, even when "Main" is selected again.
    pub(super) fn manual_override(&mut self, guid: &str) -> std::io::Result<()> {
        if guid == self.c.watch_guid && self.c.pending_return.is_some() {
            let mut next = self.c.clone();
            next.pending_return = None;
            next.save(&self.path)?;
            self.c = next;
        }
        self.watch.invalidate();
        Ok(())
    }

    pub(super) fn checked(
        &mut self,
        id: u64,
        time: Instant,
        check: Check,
        adapter: Option<Adapter>,
    ) -> Option<(Adapter, Plan)> {
        if id != self.watch.generation || self.c.watch_guid.is_empty() || self.busy {
            return None;
        }
        self.watch.checking = false;
        if time.elapsed() > Duration::from_secs(5) {
            self.watch.successes = 0;
            return None;
        }
        let profile = self.c.profile(&self.c.watch_guid)?;
        if check != Check::Recovery(true) {
            self.watch.successes = 0;
        }
        if self.pending()
            && adapter.as_ref().is_some_and(|a| {
                a.up && a.guid == self.c.watch_guid
                    && !failover::on_main(a, &self.c.watch_guid, profile)
            })
        {
            self.set_pending(false);
        }
        let changed = self.watch.last.replace(check) != Some(check);
        let english = self.c.english;
        let tr = |z, e| if english { e } else { z };
        let (a, mode, cause) = match check {
            Check::Fallback(reason) => {
                let a = adapter.filter(|a| failover::eligible(a, &self.c.watch_guid, profile))?;
                let cause = match reason {
                    Fault::Gateway => tr("旁路网关无响应", "Gateway unreachable"),
                    Fault::Forwarding => tr("外网探测失败", "Internet probes failed"),
                    Fault::Dns => tr("旁路 DNS 无响应", "DNS unavailable"),
                };
                (a, Mode::Main, cause)
            }
            Check::Recovery(true) if self.may_return() => {
                let Some(a) = adapter.filter(|a| failover::on_main(a, &self.c.watch_guid, profile))
                else {
                    self.watch.successes = 0;
                    return None;
                };
                self.watch.successes += 1;
                if self.watch.successes < failover::REQUIRED {
                    return None;
                }
                self.watch.successes = 0;
                (
                    a,
                    Mode::Alternate,
                    tr("旁路网关连续 3 轮通过", "Alternate passed 3 checks"),
                )
            }
            _ => {
                if changed {
                    match check {
                        Check::MainDown => self.record(
                            tr(
                                "主路由未通过检查，保留现有配置",
                                "Main router unavailable. Keeping current settings.",
                            )
                            .into(),
                        ),
                        Check::Uncertain => self.record(
                            tr(
                                "无法完成探测，保留现有配置",
                                "Probe unavailable. Keeping current settings.",
                            )
                            .into(),
                        ),
                        Check::Recovery(false) => self.record(
                            tr(
                                "旁路网关尚未恢复，继续使用主路由",
                                "Waiting for alternate. Staying on main router.",
                            )
                            .into(),
                        ),
                        _ => (),
                    }
                }
                return None;
            }
        };
        let plan = Plan::new(mode, self.c.follow(&a.guid), Some(profile))?;
        let Plan::Static { gateway, .. } = plan else {
            return None;
        };
        self.record(format!(
            "{} · {cause} · {} → {gateway}",
            a.name,
            a.gateway()?
        ));
        self.invalidate_read();
        self.busy = true;
        self.watch.automatic = Some(mode);
        Some((a, plan))
    }

    pub(super) fn finish_automatic(&mut self, result: Result<(), Failure>, msg: &str) -> bool {
        let Some(mode) = self.watch.automatic.take() else {
            return false;
        };
        let returning = mode == Mode::Alternate;
        let text = if result.is_ok() {
            self.set_pending(!returning);
            if returning {
                self.watch.last = Some(Check::Healthy);
            }
            let action = if returning {
                self.c
                    .text("已自动切回旁路网关", "Switched back to alternate")
            } else {
                self.c.text("已自动回退至主路由", "Switched to main router")
            };
            let address = self.c.profile(&self.c.watch_guid).map(|p| {
                if returning {
                    p.alternate
                } else {
                    p.main
                }
            });
            let suffix = address.map_or_else(String::new, |ip| format!(" {ip}"));
            format!("{action}{suffix} · {}", self.c.watch_name)
        } else {
            self.watch.last = None;
            self.watch.successes = 0;
            if returning {
                // Even if the rollback was inconclusive, keep protecting the
                // alternate. Only pause further attempts to return to it.
                self.watch.retry_return = Some(Instant::now() + Duration::from_secs(300));
            } else {
                self.watch.cooldown = Some(Instant::now() + Duration::from_secs(300));
            }
            let label = if returning {
                self.c.text("自动切回失败", "Failback failed")
            } else {
                self.c.text("自动回退失败", "Failover failed")
            };
            format!("{label} · {msg}")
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
        if self.watch.automatic == Some(Mode::Alternate) {
            return tr("正在切回旁路网关", "Switching back");
        }
        if self.watch.automatic.is_some() {
            return tr("正在回退", "Switching");
        }
        if self.watch.cooldown.is_some_and(|t| Instant::now() < t) {
            return tr("回退失败，稍后重试", "Retry paused");
        }
        if self.pending() && self.watch.retry_return.is_some_and(|t| Instant::now() < t) {
            return tr("切回暂停，稍后重试", "Failback paused");
        }
        if self.watch.checking {
            return tr("正在检测", "Checking");
        }
        match self.watch.last {
            None => tr("等待检测", "Waiting"),
            Some(Check::Healthy) => tr("连接正常", "Healthy"),
            Some(Check::Uncertain) => tr("检测未完成", "Inconclusive"),
            Some(Check::Recovery(true)) if self.watch.successes == 2 => {
                tr("旁路恢复检测 2/3", "Recovery 2/3")
            }
            Some(Check::Recovery(true)) => tr("旁路恢复检测 1/3", "Recovery 1/3"),
            Some(Check::Recovery(false)) => tr("等待旁路恢复", "Waiting for recovery"),
            Some(Check::Standby) => tr("待命 · 等待旁路网关", "Standby · waiting for alternate"),
            Some(Check::MainDown) => tr("主路由不可用", "Backup unavailable"),
            Some(Check::Fallback(_)) => tr("已回退", "Switched"),
        }
    }

    pub(super) unsafe fn set_login(&mut self, h: HWND, mode: Login) {
        let watching = !self.c.watch_guid.is_empty();
        let result = startup::set(mode, watching);
        self.login = startup::status(watching);
        if result.is_ok() && self.login == mode {
            return;
        }
        let tr = |z, e| self.c.text(z, e);
        let mut message = if mode == Login::Admin && watching {
            tr("自动回退已开启，但未能确认管理员自启。请在「偏好设置」中重试，并检查任务计划程序。",
               "Failover is active, but administrator startup could not be verified. Retry in Preferences or check Task Scheduler.")
        } else {
            tr("未能确认启动项修改，请检查任务计划程序。",
               "Could not verify the startup change. Check Task Scheduler.")
        }.to_owned();
        if let Err(e) = result {
            message.push_str(&format!("\n{e}"));
        }
        self.c.alert(h, &message);
    }

    // Both entry points end here. A command-line handoff only opens this
    // dialog. It never authorizes a saved preference or a scheduled task.
    pub(super) unsafe fn enable_watch(&mut self, h: HWND, from_preferences: bool) -> bool {
        let tr = |z, e| self.c.text(z, e);
        if !self.c.watch_guid.is_empty() {
            return true;
        }
        let Some(a) = self.current() else {
            self.c.alert(
                h,
                tr(
                    "请先在「切换网关」选择网卡。",
                    "Choose an adapter on the Switch page first.",
                ),
            );
            return true;
        };
        if self.c.profile(&a.guid).is_none() {
            self.c.alert(
                h,
                tr(
                    "请先为这张网卡设置地址。",
                    "Set up this adapter in Addresses first.",
                ),
            );
            return true;
        }
        if IsUserAnAdmin() == 0 {
            if elevate(&Launch::Setup {
                guid: a.guid.clone(),
                from_preferences,
            }) {
                return false;
            }
            self.c.alert(h, tr("未获管理员授权，自动回退和登录启动设置均未更改。",
                               "Administrator approval was not granted. Failover and sign-in settings are unchanged."));
            return true;
        }
        let Some(choice) = self.c.confirm_protection(h, a, from_preferences) else {
            return true;
        };
        let mut next = self.c.clone();
        next.watch_guid.clone_from(&a.guid);
        next.watch_name.clone_from(&a.name);
        if SetTimer(h, TIMER, next.watch_seconds * 1000, None) == 0 {
            self.c.alert(
                h,
                tr(
                    "无法启动监测，设置未更改。",
                    "Could not start monitoring. Settings are unchanged.",
                ),
            );
            return true;
        }
        if let Err(e) = next.save(&self.path) {
            KillTimer(h, TIMER);
            self.c.alert(h, &e.to_string());
            return true;
        }
        self.watch.invalidate();
        self.c = next;
        if choice == Protection::WithStartup {
            self.set_login(h, Login::Admin);
        } else {
            self.login = startup::status(true);
        }
        true
    }

    pub(super) unsafe fn toggle_watch(&mut self, h: HWND) -> bool {
        if self.c.watch_guid.is_empty() {
            return self.enable_watch(h, false);
        }
        let tr = |z, e| self.c.text(z, e);
        self.login = startup::status(true);
        let remove_task = matches!(self.login, Login::Admin | Login::Repair | Login::Unknown);
        if remove_task
            && !self.c.confirm(
                h,
                tr("关闭自动回退？", "Turn off failover?"),
                tr(
                    "关闭自动回退也会移除本程序的管理员启动任务。确认关闭？",
                    "Turning off failover also removes the administrator sign-in task. Continue?",
                ),
                tr("关闭", "Turn off"),
            )
        {
            return true;
        }
        let mut next = self.c.clone();
        next.watch_guid.clear();
        next.watch_name.clear();
        next.auto_return = false;
        next.pending_return = None;
        if let Err(e) = next.save(&self.path) {
            self.c.alert(h, &e.to_string());
            return true;
        }
        self.c = next;
        self.schedule(h);
        if remove_task {
            if let Err(e) = startup::remove_admin() {
                self.c.alert(
                    h,
                    &format!(
                        "{}\n{e}",
                        self.c.text(
                            "监测已关闭，但无法确认管理员任务是否已移除，请检查任务计划程序。",
                            "Monitoring is off. Check Task Scheduler for a remaining task."
                        )
                    ),
                );
            }
            self.login = startup::status(false);
        }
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
    fn elevation_preserves_entry_point_and_adapter_without_enabling_anything() {
        for launch in [
            Launch::Resume,
            Launch::Minimized,
            Launch::Setup {
                guid: "{AAAA-1234}".into(),
                from_preferences: true,
            },
            Launch::Setup {
                guid: "{AAAA-1234}".into(),
                from_preferences: false,
            },
        ] {
            let arg = launch.argument().unwrap();
            let args: Vec<_> = arg.split_ascii_whitespace().map(str::to_owned).collect();
            assert_eq!(Launch::parse(&args), Ok(launch));
        }
        assert!(Launch::Normal.argument().is_none());
        assert!(Launch::parse(&["--setup-login".into()]).is_err());
        assert!(Launch::parse(&["--setup-watch".into(), "--minimized".into()]).is_err());
        assert!(Launch::parse(&["--setup-login".into(), "a b".into()]).is_err());
    }

    // Exercise the real worker, adapter enumeration and result channel in a
    // tight loop. The impossible GUID cannot match a Windows network adapter.
    #[test]
    #[ignore = "manual standby soak test, 1000 Windows adapter enumerations"]
    fn standby_soak() {
        let mut c = Settings::default();
        c.watch_guid = "__NO_SUCH_CARD__".into();
        c.profiles.insert(c.watch_guid.clone(), EXAMPLE);
        let mut app = App::new(c, PathBuf::new());
        for n in 1..=1000 {
            app.check_gateway(null_mut());
            assert!(app.watch.checking);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !unsafe { app.receive(null_mut()) } {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(app.watch.last, Some(Check::Standby));
            assert!(!app.watch.checking && !app.busy && app.log.is_empty());
            if n % 50 == 0 {
                // Allow the last worker to finish posting its notification.
                std::thread::sleep(Duration::from_millis(20));
                let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
                let ok = unsafe {
                    K32GetProcessMemoryInfo(
                        GetCurrentProcess(),
                        &mut counters,
                        size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    )
                };
                assert_ne!(ok, 0);
                println!("standby,{n},{}", counters.WorkingSetSize);
            }
        }
    }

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
        assert!(app.busy && app.watch.automatic.is_some());
        assert!(app.checked(1, now, failure, Some(a)).is_none());
        assert!(app.finish_automatic(Err(Failure::Changed), "test error"));
        assert!(app.watch.cooldown.unwrap() > now);
        assert!(app.watch.notice.as_ref().unwrap().contains("test error"));
        assert!(!app.finish_automatic(Ok(()), ""));
    }
    fn setup(name: &str) -> (App, Adapter, Adapter) {
        let mut c = Settings::default();
        c.auto_return = true;
        c.watch_guid = "wired".into();
        c.profiles.insert("wired".into(), EXAMPLE);
        let dir =
            std::env::temp_dir().join(format!("gateway-return-{}-{name}", std::process::id()));
        let app = App::new(c, dir.join("settings.json"));
        let alt = Adapter {
            guid: "wired".into(),
            index: 7,
            up: true,
            addresses: vec![(STATIC_IP, PREFIX)],
            gateways: vec![GW_ALT],
            dns: vec![GW_MAIN],
            automatic_dns: Some(false),
            ..Default::default()
        };
        let main = Adapter {
            gateways: vec![GW_MAIN],
            ..alt.clone()
        };
        (app, alt, main)
    }
    fn step(app: &mut App, a: &Adapter, check: Check) -> Option<Plan> {
        app.checked(app.watch.generation, Instant::now(), check, Some(a.clone()))
            .map(|(_, p)| p)
    }
    fn complete(app: &mut App, result: Result<(), Failure>) {
        assert!(app.busy);
        app.busy = false;
        assert!(app.finish_automatic(result, "mock"));
    }
    fn cleanup(app: App) {
        if app.path.exists() {
            std::fs::remove_file(&app.path).unwrap();
            std::fs::remove_dir(app.path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn only_verified_automatic_failover_arms_return() {
        let (mut app, alt, main) = setup("armed");
        let outage = Check::Fallback(Fault::Forwarding);
        for _ in 0..4 {
            assert_eq!(step(&mut app, &main, Check::Recovery(true)), None);
        }
        app.c.auto_return = false;
        assert!(step(&mut app, &alt, outage).is_some());
        complete(&mut app, Ok(()));
        assert!(!app.pending());
        app.c.auto_return = true;
        assert!(step(&mut app, &alt, outage).is_some());
        complete(&mut app, Err(Failure::Unverified));
        assert!(!app.pending());
        cleanup(app);
    }

    #[test]
    fn full_cycle_requires_consecutive_checks_after_restart_and_restores_dns_policy() {
        for follow in [false, true] {
            let (mut app, alt, main) = setup("cycle");
            app.c.dns_by_adapter.insert("wired".into(), follow);
            let backup = step(&mut app, &alt, Check::Fallback(Fault::Gateway));
            assert_eq!(backup, Plan::new(Mode::Main, false, Some(EXAMPLE)));
            complete(&mut app, Ok(()));
            assert!(app.pending());
            let ok = Check::Recovery(true);
            assert_eq!(step(&mut app, &main, ok), None);
            let saved = Settings::load(&app.path, false).unwrap();
            let mut app = App::new(saved, app.path);
            for interruption in [Check::Recovery(false), Check::Uncertain, Check::Standby] {
                assert_eq!(step(&mut app, &main, ok), None);
                assert_eq!(step(&mut app, &main, ok), None);
                assert_eq!(step(&mut app, &main, interruption), None);
            }
            assert_eq!(step(&mut app, &main, ok), None);
            assert!(app
                .checked(
                    0,
                    Instant::now() - Duration::from_secs(9),
                    ok,
                    Some(main.clone())
                )
                .is_none());
            assert_eq!(step(&mut app, &main, ok), None);
            assert_eq!(step(&mut app, &main, ok), None);
            assert_eq!(
                step(&mut app, &main, ok),
                Plan::new(Mode::Alternate, follow, Some(EXAMPLE))
            );
            assert_eq!(step(&mut app, &main, ok), None);
            complete(&mut app, Ok(()));
            assert!(!app.pending());
            assert!(Settings::load(&app.path, false)
                .unwrap()
                .pending_return
                .is_none());
            cleanup(app);
        }
    }

    #[test]
    fn manual_and_external_changes_cancel_return_even_with_a_queued_result() {
        let (mut app, _, main) = setup("manual");
        app.set_pending(true);
        assert!(app.may_return());
        app.manual_override("other").unwrap();
        assert!(app.may_return());
        let old = app.watch.generation;
        for _ in 0..2 {
            assert_eq!(step(&mut app, &main, Check::Recovery(true)), None);
        }
        app.manual_override("wired").unwrap();
        assert!(app
            .checked(
                old,
                Instant::now(),
                Check::Recovery(true),
                Some(main.clone())
            )
            .is_none());
        assert!(!app.pending());
        assert!(Settings::load(&app.path, false)
            .unwrap()
            .pending_return
            .is_none());
        for changed in [
            Adapter {
                dhcp: true,
                ..main.clone()
            },
            Adapter {
                automatic_dns: Some(true),
                ..main.clone()
            },
            Adapter {
                gateways: vec![GW_MAIN, GW_ALT],
                ..main.clone()
            },
            Adapter {
                dns: vec![GW_ALT],
                ..main.clone()
            },
        ] {
            app.set_pending(true);
            assert!(step(&mut app, &changed, Check::Standby).is_none());
            assert!(!app.pending());
        }
        cleanup(app);
    }

    #[test]
    fn failed_return_backs_off_without_disabling_emergency_failover() {
        let (mut app, alt, main) = setup("cooldown");
        app.set_pending(true);
        for _ in 0..3 {
            step(&mut app, &main, Check::Recovery(true));
        }
        complete(&mut app, Err(Failure::RolledBack));
        assert!(app.pending() && !app.may_return());
        assert!(app.watch.cooldown.is_none());
        for _ in 0..3 {
            assert_eq!(step(&mut app, &main, Check::Recovery(true)), None);
        }
        assert!(step(&mut app, &alt, Check::Fallback(Fault::Gateway)).is_some());
        cleanup(app);
    }
}
