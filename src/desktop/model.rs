use super::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

fn modes() -> [(usize, Mode); 3] {
    [(12, Mode::Alternate), (13, Mode::Main), (14, Mode::Dhcp)]
}
fn ip(addr: Option<std::net::Ipv4Addr>) -> String {
    addr.map_or_else(|| "—".into(), |a| a.to_string())
}
fn clock() -> String {
    unsafe {
        let mut st = zeroed();
        GetLocalTime(&mut st);
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
    }
}
impl Probe {
    pub(super) fn label(self, english: bool) -> String {
        match self {
            Probe::Skipped => "—".into(),
            Probe::NoReply => if english { "No reply" } else { "无响应" }.into(),
            Probe::Reply(0) => "< 1 ms".into(),
            Probe::Reply(ms) => format!("{ms} ms"),
        }
    }
}
fn ping_summary(history: &PingHistory, index: usize, english: bool) -> String {
    let (mut replies, mut missed, mut sum, mut peak) = (0u64, 0u64, 0u64, 0);
    for pair in history {
        match pair[index] {
            Probe::Reply(ms) => {
                replies += 1;
                sum += u64::from(ms);
                peak = peak.max(ms);
            }
            Probe::NoReply => missed += 1,
            Probe::Skipped => (),
        }
    }
    let total = replies + missed;
    if total == 0 {
        return "—".into();
    }
    let misses = if english {
        format!("Missed {missed}/{total}")
    } else {
        format!("无响应 {missed}/{total}")
    };
    if replies == 0 {
        return misses;
    }
    let mean = Probe::Reply(((sum + replies / 2) / replies) as u32).label(english);
    let peak = Probe::Reply(peak).label(english);
    if english {
        format!("Avg {mean}   ·   Max {peak}   ·   {misses}")
    } else {
        format!("平均 {mean}   ·   最高 {peak}   ·   {misses}")
    }
}

impl App {
    pub(super) fn tray_tip(&self) -> String {
        let c = &self.c;
        let mut tip = format!("Gateway Switch · {}", self.title());
        let name_at = tip.len();
        if !self.ping_at.is_empty() {
            tip.push_str(&format!(
                "\n{} {} · {} {} · {} {}",
                c.text("上次 Ping", "Last ping"),
                self.ping_at,
                c.text("网关", "Gateway"),
                self.snapshot.gateway.label(c.english),
                c.text("外网", "Internet"),
                self.snapshot.internet.label(c.english)
            ));
        }
        if !c.watch_guid.is_empty() {
            tip.push_str(&format!(
                "\n{} · {}",
                c.text("自动回退", "Failover"),
                self.watch_status()
            ));
        }
        // Fit the adapter name on the first line without truncating the
        // measured values or splitting a UTF-16 surrogate pair in szTip.
        if let Some(a) = self.current() {
            let extra = format!(" · {}", a.name);
            let space = 127usize.saturating_sub(tip.encode_utf16().count());
            if extra.encode_utf16().count() <= space {
                tip.insert_str(name_at, &extra);
            }
        }
        tip
    }

    pub(super) fn new(c: Settings, path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            login: Login::Unknown,
            c,
            path,
            tab: 0,
            watch: watch::Watch::default(),
            updates: updates::Updates::default(),
            sample: (Instant::now(), 0),
            stats: String::new(),
            snapshot: Snapshot::default(),
            ping_at: String::new(),
            history: PingHistory::default(),
            generation: 0,
            reading: false,
            busy: false,
            failed: false,
            last: Instant::now(),
            tx,
            rx,
            log: vec![],
        }
    }
    pub(super) fn current(&self) -> Option<&Adapter> {
        select(&self.snapshot.list, &self.c.adapter, self.c.show_all)
    }
    pub(super) fn title(&self) -> &'static str {
        let tr = |z, e| self.c.text(z, e);
        if self.busy {
            return tr("正在应用配置", "Applying changes");
        }
        if self.failed {
            return tr("读取失败", "Read failed");
        }
        match self.current() {
            None if self.reading => tr("正在读取", "Reading network"),
            None => tr("未选择网卡", "No adapter"),
            Some(a) if !a.up => tr("连接已断开", "Disconnected"),
            Some(a) => match a.mode(self.c.profile(&a.guid)) {
                Some(Mode::Alternate) => tr("旁路网关", "Alternate gateway"),
                Some(Mode::Main) => tr("主路由", "Main router"),
                Some(Mode::Dhcp) => tr("自动获取 · DHCP", "Automatic · DHCP"),
                None => tr("其他静态配置", "Custom IPv4"),
            },
        }
    }
    pub(super) fn record(&mut self, s: String) {
        if self.log.len() >= 12 {
            self.log.remove(0);
        }
        self.log.push(format!("{}    {s}", clock()));
    }

    // Worker threads send owned snapshots. Only the UI thread changes the view.
    pub(super) fn spawn(&self, h: HWND, job: impl FnOnce() -> Event + Send + 'static) {
        let tx = self.tx.clone();
        let hwnd = h as usize;
        std::thread::spawn(move || {
            if tx.send(job()).is_ok() {
                unsafe {
                    PostMessageW(hwnd as HWND, READY, 0, 0);
                }
            }
        });
    }
    pub(super) fn refresh(&mut self, h: HWND) {
        if self.busy || self.reading {
            return;
        }
        self.reading = true;
        self.generation += 1;
        let id = self.generation;
        self.last = Instant::now();
        let adapter = self.c.adapter.clone();
        let all = self.c.show_all;
        self.spawn(h, move || {
            Event::Read(id, win::read(&adapter, all), clock())
        });
    }
    pub(super) fn invalidate_read(&mut self) {
        self.generation += 1;
        self.reading = false;
        self.ping_at.clear();
        self.history = PingHistory::default();
        self.snapshot.gateway = Probe::Skipped;
        self.snapshot.internet = Probe::Skipped;
    }
    fn accept_snapshot(&mut self, snapshot: Snapshot, time: String) {
        let previous = self.current();
        let next = select(&snapshot.list, &self.c.adapter, self.c.show_all);
        let same_path = previous.zip(next).is_some_and(|(a, b)| {
            a.guid == b.guid && a.index == b.index && a.ip() == b.ip() && a.gateway() == b.gateway()
        });
        let sampled = !matches!(
            (snapshot.gateway, snapshot.internet),
            (Probe::Skipped, Probe::Skipped)
        );
        if !same_path || !sampled {
            self.history = PingHistory::default();
        }
        if sampled {
            self.history.rotate_left(1);
            self.history[HISTORY_LEN - 1] = [snapshot.gateway, snapshot.internet];
            self.ping_at = time;
        } else {
            self.ping_at.clear();
        }
        self.snapshot = snapshot;
    }
    pub(super) unsafe fn receive(&mut self, h: HWND) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Update(id, scheduled, event) => {
                    changed = true;
                    self.update_received(h, id, scheduled, event);
                    if self.updates.restarting {
                        break;
                    }
                }
                Event::Read(id, result, time) => {
                    if id != self.generation {
                        continue;
                    }
                    changed = true;
                    self.reading = false;
                    self.failed = result.is_err();
                    let snapshot = result.unwrap_or_else(|e| {
                        self.record(e.to_string());
                        Snapshot::default()
                    });
                    self.accept_snapshot(snapshot, time);
                }
                Event::Checked(id, time, result, adapter) => {
                    if let Some((a, plan)) = self.checked(id, time, result, adapter) {
                        self.spawn(h, move || Event::Applied(apply::automatic(&a, plan)));
                    }
                    changed = true;
                }
                Event::Applied(result) => {
                    changed = true;
                    self.busy = false;
                    let tr = |z, e| self.c.text(z, e);
                    let msg = match result {
                        Ok(()) => tr("已应用并回读确认", "Applied and verified"),
                        Err(Failure::RolledBack) => tr(
                            "旁路验证未通过，已退回主路由",
                            "Alternate verification failed. Restored main router.",
                        ),
                        Err(Failure::Denied) => tr(
                            "未获得管理员权限，未执行切换",
                            "Administrator approval was not granted.",
                        ),
                        Err(Failure::Changed | Failure::ChangedAfterAddress) => tr(
                            "网卡已变化，已停止。请检查地址和 DNS。",
                            "Adapter changed. Check address and DNS.",
                        ),
                        Err(Failure::Address) => tr(
                            "地址设置失败，未执行 DNS 步骤。",
                            "Address step failed. DNS step skipped.",
                        ),
                        Err(Failure::Dns) => tr(
                            "地址已设置，但 DNS 设置失败。请检查连接或恢复 DHCP。",
                            "Address changed but DNS failed. Check the connection or restore DHCP.",
                        ),
                        Err(Failure::Conflict) => tr(
                            "另一张本机网卡已占用此静态地址，未执行切换。",
                            "Another local adapter already uses this address. No changes made.",
                        ),
                        Err(Failure::Unverified) => tr(
                            "命令已执行，尚未确认结果。请刷新网络状态。",
                            "Commands completed. Refresh to verify the network settings.",
                        ),
                        Err(Failure::Launch) => tr(
                            "无法完成提权操作，请检查当前配置。",
                            "Could not complete elevation. Check the current settings.",
                        ),
                    };
                    let automatic = self.finish_automatic(result, msg);
                    if !automatic {
                        self.record(msg.into());
                    }
                    self.snapshot = Snapshot::default();
                    self.refresh(h);
                    if result.is_err() && !automatic {
                        reveal(h);
                        self.c.alert(h, msg)
                    }
                }
            }
        }
        changed
    }
    pub(super) fn update(&self) -> panel::Repaint {
        let c = &self.c;
        let tr = |z, e| c.text(z, e);
        let a = self.current();
        let profile = a.and_then(|a| c.profile(&a.guid));
        let follow = a.is_some_and(|a| c.follow(&a.guid));
        let gw = ip(a.and_then(Adapter::gateway));
        let mut rows = Vec::with_capacity(5);
        let mut row = |id, label: &str, value: String| rows.push((id, label.to_owned(), value));
        let gateway_timeout = matches!(self.snapshot.gateway, Probe::NoReply);
        let internet_timeout = matches!(self.snapshot.internet, Probe::NoReply);
        let warning = gateway_timeout || internet_timeout;
        let mut hint = String::new();
        let auto = tr("自动选择", "Automatic");
        match self.tab {
            0 => {
                hint = profile.map_or_else(
                    || {
                        tr(
                            "先选择网卡，再点「地址设置」",
                            "Select adapter, then Addresses",
                        )
                        .into()
                    },
                    |p| {
                        format!(
                            "{}   {}/{}",
                            tr("静态地址", "Static IP"),
                            p.address,
                            p.prefix
                        )
                    },
                );
                if a.is_some_and(|a| !c.watch_guid.is_empty() && a.guid == c.watch_guid) {
                    hint = format!(
                        "{}   ·   {}",
                        tr("自动回退", "Failover"),
                        self.watch_status()
                    );
                }
                row(
                    10,
                    tr("网络适配器", "Adapter"),
                    a.map_or_else(
                        || tr("选择网卡", "Choose adapter").into(),
                        |a| a.name.clone(),
                    ),
                );
                row(
                    11,
                    tr("DNS 跟随网关", "DNS follows gateway"),
                    if follow {
                        tr("跟随所选网关", "Use selected gateway").into()
                    } else {
                        profile.map_or_else(
                            || tr("使用主路由", "Main router").into(),
                            |p| format!("{} {}", tr("固定", "Fixed"), p.main),
                        )
                    },
                );
                row(
                    12,
                    tr("旁路网关", "Alternate gateway"),
                    ip(profile.map(|p| p.alternate)),
                );
                row(13, tr("主路由", "Main router"), ip(profile.map(|p| p.main)));
                row(14, tr("自动获取", "Automatic"), "DHCP".into());
            }
            1 => {
                let dns = a
                    .map(|a| {
                        a.dns
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "—".into());
                hint = a.map_or(String::new(), |a| a.desc.clone());
                row(
                    0,
                    tr("IPv4 地址", "IPv4 address"),
                    a.and_then(|a| a.addresses.first())
                        .map_or_else(|| "—".into(), |(ip, n)| format!("{ip}/{n}")),
                );
                row(0, tr("默认网关", "Default gateway"), gw.clone());
                row(0, "DNS", dns);
                row(
                    0,
                    tr("系统出口地址", "System source IP"),
                    ip(self.snapshot.outgoing),
                );
                row(
                    24,
                    tr("显示虚拟网卡", "Show virtual adapters"),
                    String::new(),
                );
            }
            2 => {
                if !c.watch_guid.is_empty() {
                    hint = match self.login {
                        Login::Admin => tr(
                            "登录后自动监测，无需再次授权",
                            "Failover starts at sign-in without a prompt",
                        ),
                        Login::On => {
                            tr("登录后需授权才能监测", "Failover needs approval at sign-in")
                        }
                        Login::Off => tr(
                            "自动回退已开，登录后需手动启动",
                            "Failover on · Start the app manually",
                        ),
                        _ => tr("请检查登录启动项", "Check sign-in settings"),
                    }
                    .into();
                }
                row(
                    30,
                    tr("登录时自动启动", "Start at sign-in"),
                    match self.login {
                        Login::Admin => tr("管理员启动", "Administrator"),
                        Login::On => tr("普通启动", "Standard"),
                        Login::Off => tr("关闭", "Off"),
                        Login::Repair => tr("请重新设置管理员启动", "Repair administrator startup"),
                        Login::Stale => tr("请重新设置普通启动", "Repair standard startup"),
                        Login::Unknown => tr("无法读取启动项", "Unable to read entry"),
                    }
                    .into(),
                );
                row(
                    31,
                    tr("启动时最小化到托盘", "Start minimized to tray"),
                    String::new(),
                );
                row(32, tr("关闭时退出应用", "Quit on close"), String::new());
                row(33, tr("主题", "Theme"), String::new());
                row(34, "语言  /  Language", tr("简体中文", "English").into());
            }
            updates::TAB => {
                let (status, label, action) = self.updates.rows(c);
                hint = status;
                row(
                    updates::PROJECT,
                    "Gateway Switch",
                    crate::update::CURRENT.into(),
                );
                row(60, &label, action);
                row(61, tr("每日检查更新", "Check daily"), String::new());
                row(
                    62,
                    tr("自动安装并重启", "Install automatically"),
                    String::new(),
                );
                row(63, tr("包含预发布版", "Include previews"), String::new());
            }
            watch::TAB => {
                let on = !c.watch_guid.is_empty();
                hint = if on {
                    let login = match self.login {
                        Login::Admin => tr("管理员自启", "Admin startup"),
                        Login::On => tr("普通自启 · 需授权", "Sign-in prompt"),
                        Login::Off => tr("未开启自启", "Manual start"),
                        _ => tr("自启待检查", "Check startup"),
                    };
                    format!("{login}  ·  {}", self.watch_status())
                } else {
                    self.watch_status().into()
                };
                // The selected adapter can differ from the one being monitored.
                let protected = if on {
                    c.profile(&c.watch_guid)
                } else {
                    profile
                };
                let missing = tr("请先设置地址", "Set up addresses first");
                row(
                    50,
                    tr("故障时回退到主路由", "Fail over to main router"),
                    protected.map_or_else(|| missing.into(), |p| p.main.to_string()),
                );
                row(
                    51,
                    tr("检查间隔", "Check interval"),
                    format!("{} {}", c.watch_seconds, tr("秒", "seconds")),
                );
                row(
                    0,
                    tr("保护网卡", "Protected adapter"),
                    if on {
                        self.snapshot
                            .list
                            .iter()
                            .find(|a| a.guid == c.watch_guid)
                            .map_or_else(|| c.watch_name.clone(), |a| a.name.clone())
                    } else {
                        a.map_or_else(
                            || tr("请先选择网卡", "Choose an adapter").into(),
                            |a| a.name.clone(),
                        )
                    },
                );
                row(
                    52,
                    tr("恢复后切回旁路网关", "Return to alternate"),
                    protected.map_or_else(|| missing.into(), |p| p.alternate.to_string()),
                );
                row(
                    0,
                    tr("切回后的 DNS", "DNS after return"),
                    if !on || !c.auto_return {
                        tr("自动切回未开启", "Automatic return is off").into()
                    } else if let Some(Plan::Static { gateway, dns, .. }) =
                        Plan::new(Mode::Alternate, c.follow(&c.watch_guid), protected)
                    {
                        let label = if dns == gateway {
                            tr("旁路网关", "Alternate")
                        } else {
                            tr("主路由", "Main router")
                        };
                        format!("{label}  ·  {dns}")
                    } else {
                        missing.into()
                    },
                );
            }
            _ => {
                hint = format!(
                    "Ping   ·   {} {HISTORY_LEN} {}",
                    tr("最近", "Last"),
                    tr("次探测", "checks")
                );
                row(
                    0,
                    &format!("{}  {gw}", tr("网关", "Gateway")),
                    ping_summary(&self.history, 0, c.english),
                );
                row(
                    0,
                    &format!("{}  {PING_TARGET}", tr("外网", "Internet")),
                    ping_summary(&self.history, 1, c.english),
                );
                row(
                    42,
                    tr("自动刷新", "Auto refresh"),
                    if c.auto_refresh {
                        tr("每 6 秒", "Every 6 seconds")
                    } else {
                        tr("手动刷新 · F5", "Manual · F5")
                    }
                    .into(),
                );
                row(
                    43,
                    tr("网卡详情", "Adapter details"),
                    tr("查看详情", "View details").into(),
                );
                row(
                    44,
                    tr("操作日志", "Activity log"),
                    tr("查看记录", "View log").into(),
                );
            }
        }
        VIEW.with_borrow_mut(|current| {
            let mut v = panel::View {
                english: c.english,
                dark: c.dark,
                tab: self.tab,
                pings: [self.snapshot.gateway, self.snapshot.internet],
                focus: current.focus,
                hover: current.hover,
                pressed: current.pressed,
                ..Default::default()
            };
            v.active = a.is_some_and(|a| a.up && a.ip().is_some()) && !self.busy;
            v.title = if let Some(a) = a {
                format!(
                    "{}   ·   {}",
                    a.name,
                    if a.up {
                        tr("已连接", "Connected")
                    } else {
                        tr("未连接", "Offline")
                    }
                )
            } else {
                tr("网络适配器", "Network adapter").into()
            };
            v.updated = if !c.auto_refresh && !self.ping_at.is_empty() {
                format!("{} {}", tr("上次更新", "Updated"), self.ping_at)
            } else {
                String::new()
            };
            v.detail = self.title().into();
            v.addresses = [ip(a.and_then(Adapter::ip)), gw.clone()];
            if a.is_none() {
                v.title = if self.failed {
                    tr("请查看诊断日志", "Check the activity log")
                } else if c.adapter.is_empty() {
                    auto
                } else {
                    tr("请重新连接或更换网卡", "Reconnect or change adapter")
                }
                .into();
            }
            // The active mode describes Windows now. A saved DNS preference
            // applies on the next manual switch or automatic return.
            v.selected = modes()
                .into_iter()
                .find(|(_, mode)| a.and_then(|a| a.mode(profile)) == Some(*mode))
                .map(|(id, _)| id);
            v.has_profile = profile.is_some();
            v.pending = a.and_then(|adapter| {
                let plan = Plan::new(adapter.mode(profile)?, follow, profile)?;
                if !plan.matches_address(adapter) {
                    Some(tr("应用预设", "Apply preset"))
                } else if adapter.automatic_dns.is_none() {
                    Some(tr("DNS 未确认", "DNS unknown"))
                } else if !plan.matches(adapter) {
                    Some(tr("DNS 待应用", "DNS pending"))
                } else {
                    None
                }
            });
            v.hint = hint;
            v.refresh = if self.reading {
                tr("读取中", "Reading")
            } else {
                tr("刷新", "Refresh")
            }
            .into();
            v.warning = (warning && self.tab == 3)
                || (self.tab == watch::TAB
                    && matches!(
                        self.watch.last,
                        Some(failover::Check::MainDown | failover::Check::Uncertain)
                    ));
            if warning && self.tab == 3 {
                v.hint = match (gateway_timeout, internet_timeout) {
                    (true, true) => tr("两项 Ping 均无响应", "Neither target replied to ping"),
                    (true, false) => tr("网关未响应 ICMP", "No ICMP reply from gateway"),
                    _ => tr(
                        "外网探测地址未响应 ICMP",
                        "No ICMP reply from internet target",
                    ),
                }
                .into();
            }
            v.checked = [
                (11, follow),
                (24, c.show_all),
                (31, c.hidden),
                (32, c.quit_on_close),
                (42, c.auto_refresh),
                (50, !c.watch_guid.is_empty()),
                (52, c.auto_return),
                (61, c.check_updates),
                (62, c.auto_install),
                (63, c.preview_updates),
            ]
            .into_iter()
            .filter_map(|(id, on)| on.then_some(id))
            .collect();
            v.rows = rows;
            v.stats.clone_from(&self.stats);
            v.busy = self.busy;
            v.available = a.is_some();
            current.replace(v)
        })
    }
    unsafe fn choose(&self, h: HWND) -> Option<String> {
        let mut choices = vec![(
            String::new(),
            self.c.text("自动选择", "Automatic").to_string(),
        )];
        choices.extend(
            self.snapshot
                .list
                .iter()
                .filter(|a| self.c.show_all || !a.noisy())
                .map(|a| {
                    let label = format!("{}   ·   {}   ·   #{}", a.name, ip(a.ip()), a.index);
                    (a.guid.clone(), label)
                }),
        );
        Self::choose_option(h, 10, &self.c.adapter, choices)
    }
    unsafe fn choose_option<T: PartialEq>(
        h: HWND,
        id: usize,
        current: &T,
        choices: Vec<(T, String)>,
    ) -> Option<T> {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for (i, (value, label)) in choices.iter().enumerate() {
            AppendMenuW(
                menu,
                if value == current { MF_CHECKED } else { 0 },
                i + 1,
                wide(&label.replace('&', "&&")).as_ptr(),
            );
        }
        let mut pt = panel::anchor(id);
        let mut r = zeroed();
        GetClientRect(h, &mut r);
        pt.x = pt.x * r.right / WIDTH;
        pt.y = pt.y * r.bottom / HEIGHT;
        ClientToScreen(h, &mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTALIGN,
            pt.x,
            pt.y,
            0,
            h,
            null(),
        ) as usize;
        DestroyMenu(menu);
        choices
            .into_iter()
            .nth(cmd.checked_sub(1)?)
            .map(|(value, _)| value)
    }
    unsafe fn switch(&mut self, h: HWND, mode: Mode) {
        let Some(a) = self.current().cloned() else {
            return;
        };
        let Some(plan) = Plan::new(mode, self.c.follow(&a.guid), self.c.profile(&a.guid)) else {
            self.edit_profile(h);
            return;
        };
        let tr = |z, e| self.c.text(z, e);
        let summary = match plan {
            Plan::Static {
                profile,
                gateway,
                dns,
            } => format!(
                "IPv4   {}/{}\n{}   {gateway}\nDNS   {dns}",
                profile.address,
                profile.prefix,
                tr("网关", "Gateway")
            ),
            Plan::Dhcp => tr(
                "IP 和 DNS 均恢复自动获取",
                "Obtain both IP and DNS automatically",
            )
            .to_owned(),
        };
        let target = format!("{}   ·   #{}", a.name, a.index);
        let msg = format!(
            "{target}\n{}\n\n{summary}\n\n{}",
            a.desc,
            tr(
                "此操作会替换现有的 IPv4 配置，可能导致断网。确认继续？",
                "This replaces the current IPv4 settings and may interrupt connectivity. Continue?"
            )
        );
        if !self.c.confirm(
            h,
            tr("应用网络配置？", "Apply network settings?"),
            &msg,
            tr("确认应用", "Apply"),
        ) {
            return;
        }
        self.invalidate_read();
        if let Err(e) = self.manual_override(&a.guid) {
            self.c.alert(
                h,
                &format!(
                    "{}\n{e}",
                    self.c.text(
                        "无法取消待切回状态，已停止操作。",
                        "Cannot cancel pending failback. Switch stopped."
                    )
                ),
            );
            return;
        }
        self.busy = true;
        self.record(format!("{target}    {}", summary.replace('\n', "   ")));
        self.spawn(h, move || Event::Applied(apply::request(&a, plan)));
    }

    pub(super) unsafe fn act(&mut self, h: HWND, id: usize) -> bool {
        if !action_enabled(id, self.busy, self.current().is_some()) {
            return true;
        }
        match id {
            1..=4 => {
                self.tab = id - 1;
                if self.tab == 2 {
                    self.login = startup::status(!self.c.watch_guid.is_empty());
                }
            }
            7 => {
                self.tab = watch::TAB;
                if !self.c.watch_guid.is_empty() {
                    self.login = startup::status(true);
                }
            }
            8 => self.edit_profile(h),
            9 => self.tab = updates::TAB,
            updates::PROJECT | updates::STAR => self.open_project(h, id),
            60 => self.check_update(h, false),
            61..=63 => self.update_preferences(h, id),
            50 => return self.toggle_watch(h),
            5 => self.refresh(h),
            6 => return false,
            12..=14 => self.switch(h, modes()[id - 12].1),
            _ => return self.edit_setting_or_show_details(h, id),
        }
        true
    }

    unsafe fn edit_setting_or_show_details(&mut self, h: HWND, id: usize) -> bool {
        let mut next = self.c.clone();
        let english = self.c.english;
        let tr = |z, e| if english { e } else { z };
        match id {
            52 => {
                if next.watch_guid.is_empty() {
                    self.c.alert(
                        h,
                        tr("请先开启故障自动回退。", "Enable automatic failover first."),
                    );
                    return true;
                }
                if !next.auto_return {
                    let Some(msg) = next.failback_prompt() else {
                        self.c.alert(
                            h,
                            tr(
                                "请先为受保护的网卡设置地址。",
                                "Set up addresses for the protected adapter first.",
                            ),
                        );
                        return true;
                    };
                    if !next.confirm(
                        h,
                        tr("恢复后切回旁路网关？", "Return to the alternate gateway?"),
                        &msg,
                        tr("开启自动切回", "Enable failback"),
                    ) {
                        return true;
                    }
                }
                next.auto_return = !next.auto_return;
                next.pending_return = None;
            }
            51 => {
                let options = failover::INTERVALS
                    .into_iter()
                    .map(|s| (s, format!("{s} {}", tr("秒", "seconds"))))
                    .collect();
                let Some(seconds) = Self::choose_option(h, 51, &self.c.watch_seconds, options)
                else {
                    return true;
                };
                if seconds == self.c.watch_seconds {
                    return true;
                }
                next.watch_seconds = seconds;
            }
            10 => {
                let Some(guid) = self.choose(h) else {
                    return true;
                };
                next.adapter = guid;
            }
            11 => {
                if let Some(a) = self.current() {
                    next.dns_by_adapter
                        .insert(a.guid.clone(), !self.c.follow(&a.guid));
                }
            }
            24 => next.show_all = !next.show_all,
            30 => {
                let watching = !self.c.watch_guid.is_empty();
                self.login = startup::status(watching);
                let chinese = !english && panel::chinese_menu_label(h) == "简体中文";
                let menu_text = |z, e| if chinese { z } else { e };
                let options = vec![
                    (Login::Off, menu_text("关闭", "Off").into()),
                    (Login::On, menu_text("普通启动", "Standard").into()),
                    (
                        Login::Admin,
                        menu_text("管理员启动 · 自动回退", "Administrator · failover").into(),
                    ),
                ];
                let Some(mode) = Self::choose_option(h, 30, &self.login, options) else {
                    return true;
                };
                if mode == Login::Admin {
                    if !watching {
                        return self.enable_watch(h, true);
                    }
                    let msg = tr("将当前版本复制到 Program Files，并为当前账户创建登录计划任务。每次登录都将以管理员身份启动整个程序，无需再次确认。不会保存密码。\n\n在这里选择「关闭」可删除任务。是否继续？",
                        "Copy this version to Program Files and register a sign-in task for this user? The app will run as administrator at each sign-in without another prompt. No password is saved. Choose Off to remove the task.");
                    if !self.c.confirm(
                        h,
                        tr("启用管理员启动？", "Start as administrator?"),
                        msg,
                        tr("启用", "Enable"),
                    ) {
                        return true;
                    }
                }
                self.set_login(h, mode);
            }
            31 => next.hidden = !next.hidden,
            32 => next.quit_on_close = !next.quit_on_close,
            33 | 35 => next.dark = id == 35,
            34 => {
                let Some(selected) = Self::choose_option(
                    h,
                    34,
                    &english,
                    vec![
                        (false, panel::chinese_menu_label(h).into()),
                        (true, "English".into()),
                    ],
                ) else {
                    return true;
                };
                if selected == english {
                    return true;
                }
                next.english = selected;
            }
            42 => next.auto_refresh = !next.auto_refresh,
            43 => {
                if let Some(a) = self.current() {
                    let ips = a
                        .addresses
                        .iter()
                        .map(|(i, n)| format!("{i}/{n}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let addr = |v: &[std::net::Ipv4Addr]| {
                        v.iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    self.c.info(h,tr("网络详情","Network details"),&format!("{}   #{}\n{}\n{}\n\nIPv4    {ips}\nDHCP    {}\n{}    {}\nDNS    {}\n{}    {}",
                        a.name,a.index,a.desc,a.guid,if a.dhcp{tr("开启","On")}else{tr("关闭","Off")},
                        tr("网关","Gateway"),addr(&a.gateways),addr(&a.dns),
                        tr("系统出口地址","System source IP"),ip(self.snapshot.outgoing)));
                } else {
                    self.c
                        .alert(h, tr("请先选择网卡", "Choose an adapter first"))
                }
            }
            44 => {
                if self.log.is_empty() {
                    self.c
                        .alert(h, tr("本次运行暂无操作", "No activity this session"))
                } else {
                    self.c
                        .info(h, tr("操作日志", "Activity"), &self.log.join("\n"))
                }
            }
            _ => (),
        }
        if matches!(id, 10 | 11 | 24 | 31..=35 | 42 | 51 | 52) {
            if let Err(e) = next.save(&self.path) {
                self.c.alert(
                    h,
                    &format!("{}\n{e}", tr("偏好未保存", "Could not save preferences")),
                );
                return true;
            }
            self.c = next;
            if matches!(id, 51 | 52) || (id == 11 && !self.c.watch_guid.is_empty()) {
                self.schedule(h);
            }
            if matches!(id, 33 | 35) {
                theme(h, self.c.dark)
            }
            if id == 10 || id == 24 || (id == 42 && self.c.auto_refresh) {
                self.invalidate_read();
                self.refresh(h);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_gateway_survives_a_pending_dns_change() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.c.profiles.insert("lan".into(), EXAMPLE);
        app.snapshot.list.push(Adapter {
            guid: "lan".into(),
            up: true,
            addresses: vec![(STATIC_IP, PREFIX)],
            gateways: vec![GW_ALT],
            dns: vec![GW_MAIN],
            automatic_dns: Some(false),
            ..Default::default()
        });
        app.update();
        VIEW.with_borrow(|v| assert_eq!((v.selected, v.pending), (Some(12), None)));
        app.c.dns_by_adapter.insert("lan".into(), true);
        app.update();
        VIEW.with_borrow(|v| assert_eq!((v.selected, v.pending), (Some(12), Some("DNS 待应用"))));
        let a = &mut app.snapshot.list[0];
        assert!(!Plan::new(Mode::Alternate, true, Some(EXAMPLE))
            .unwrap()
            .matches(a));
        a.dns = vec![GW_ALT];
        app.update();
        VIEW.with_borrow(|v| assert_eq!((v.selected, v.pending), (Some(12), None)));
        app.snapshot.list[0].dhcp = true;
        app.snapshot.list[0].automatic_dns = None;
        app.update();
        VIEW.with_borrow(|v| assert_eq!((v.selected, v.pending), (Some(14), Some("DNS 未确认"))));
        app.snapshot.list[0].automatic_dns = Some(true);
        app.update();
        VIEW.with_borrow(|v| assert_eq!((v.selected, v.pending), (Some(14), None)));
    }

    fn sample(guid: &str, gateway: std::net::Ipv4Addr, net: Probe) -> Snapshot {
        Snapshot {
            list: vec![Adapter {
                guid: guid.into(),
                name: "LAN".into(),
                index: 1,
                up: true,
                addresses: vec![(STATIC_IP, PREFIX)],
                gateways: vec![gateway],
                ..Default::default()
            }],
            gateway: Probe::Reply(0),
            internet: net,
            ..Default::default()
        }
    }
    #[test]
    fn sign_in_and_monitoring_show_independent_verified_states() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.c.watch_guid = "a".into();
        app.c.profiles.insert("a".into(), EXAMPLE);
        for (login, pref, watch) in [
            (Login::Off, "关闭", "未开启自启"),
            (Login::On, "普通启动", "普通自启"),
            (Login::Admin, "管理员启动", "管理员自启"),
            (Login::Unknown, "无法读取启动项", "自启待检查"),
            (Login::Repair, "请重新设置管理员启动", "自启待检查"),
        ] {
            app.login = login;
            app.tab = 2;
            app.update();
            VIEW.with_borrow(|v| {
                assert_eq!(v.rows[0].2, pref);
                assert!(!v.hint.is_empty());
            });
            app.tab = watch::TAB;
            app.update();
            VIEW.with_borrow(|v| {
                assert!(v.hint.contains(watch));
                assert!(v.checked.contains(&50));
            });
        }
        app.c.watch_guid.clear();
        app.login = Login::On;
        app.tab = 2;
        app.update();
        VIEW.with_borrow(|v| {
            assert_eq!(v.rows[0].2, "普通启动");
            assert!(v.hint.is_empty());
        });
    }

    #[test]
    fn ping_matches_across_tabs_and_tray_and_clears_when_switching() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.accept_snapshot(sample("a", GW_ALT, Probe::NoReply), "12:34:56".into());
        for tab in 0..5 {
            app.tab = tab;
            app.update();
            VIEW.with_borrow(|v| {
                assert!(v.active);
                let [gw, net] = v.pings;
                assert_eq!(gw.label(false), "< 1 ms");
                assert_eq!(net.label(false), "无响应");
                if tab == 3 {
                    assert!(v.warning);
                    assert!(v.rows[0].2.contains("平均 < 1 ms"));
                    assert_eq!(v.rows[1].2, "无响应 1/1");
                }
            });
        }
        assert!(app.tray_tip().contains("12:34:56"));
        assert!(app.tray_tip().contains("外网 无响应"));
        app.c.english = true;
        app.c.auto_refresh = false;
        app.update();
        VIEW.with_borrow(|v| assert_eq!(v.updated, "Updated 12:34:56"));
        app.c.auto_refresh = true;
        app.update();
        VIEW.with_borrow(|v| assert!(v.updated.is_empty()));
        assert!(app.tray_tip().contains("Internet No reply"));
        app.invalidate_read();
        assert!(!app.tray_tip().contains("Ping"));
        assert_eq!(app.history[HISTORY_LEN - 1][0].label(true), "—");
    }
    #[test]
    fn log_keeps_only_the_entries_shown_in_activity() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        for n in 0..1000 {
            app.record(format!("entry {n}"));
        }
        assert_eq!(app.log.len(), 12);
        assert!(app.log[0].ends_with("entry 988"));
        assert!(app.log[11].ends_with("entry 999"));
    }
    #[test]
    fn summary_uses_only_replies_for_latency_and_only_attempts_for_misses() {
        let mut history = [[Probe::Skipped; 2]; HISTORY_LEN];
        assert_eq!(ping_summary(&history, 0, true), "—");
        history[0] = [Probe::Reply(0), Probe::NoReply];
        history[1][0] = Probe::NoReply;
        history[2][0] = Probe::Reply(5);
        assert_eq!(
            ping_summary(&history, 0, true),
            "Avg 3 ms   ·   Max 5 ms   ·   Missed 1/3"
        );
        assert_eq!(ping_summary(&history, 1, false), "无响应 1/1");
    }
    #[test]
    fn ping_history_is_bounded_and_tracks_only_the_current_path() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        for ms in 1..=20 {
            app.accept_snapshot(sample("a", GW_ALT, Probe::Reply(ms)), "12:00:00".into());
        }
        assert!(matches!(app.history[0][1], Probe::Reply(5)));
        assert!(matches!(app.history[HISTORY_LEN - 1][1], Probe::Reply(20)));
        for (guid, gw) in [("a", GW_MAIN), ("b", GW_MAIN)] {
            app.accept_snapshot(sample(guid, gw, Probe::Reply(1)), "12:00:01".into());
            assert!(matches!(app.history[HISTORY_LEN - 2][1], Probe::Skipped));
            assert!(matches!(app.history[HISTORY_LEN - 1][1], Probe::Reply(1)));
        }
        app.accept_snapshot(Snapshot::default(), "12:00:02".into());
        assert!(app.ping_at.is_empty());
        assert!(matches!(app.history[HISTORY_LEN - 1][1], Probe::Skipped));
    }

    #[test]
    fn return_control_shows_saved_choice_and_locks_during_writes() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.tab = watch::TAB;
        app.c.watch_guid = "lan".into();
        app.c.auto_return = true;
        app.update();
        assert_eq!(panel::hit(731, 398), 52);
        VIEW.with_borrow(|v| assert!(v.checked.contains(&52)));
        app.busy = true;
        app.update();
        assert_eq!(panel::hit(731, 398), 0);
        assert!(unsafe { app.act(null_mut(), 52) });
        assert!(app.c.auto_return);
    }

    #[test]
    fn exit_and_refresh_are_disabled_while_applying() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        for busy in [true, false] {
            app.busy = busy;
            app.update();
            assert_eq!(panel::hit(70, 472), if busy { 0 } else { 6 });
            assert_eq!(panel::hit(721, 38), if busy { 0 } else { 5 });
            assert_eq!(action_enabled(6, busy, false), !busy);
            assert_eq!(unsafe { app.act(null_mut(), 6) }, busy);
        }
    }

    #[test]
    fn stale_refresh_cannot_replace_new_selection() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.generation = 2;
        app.reading = true;
        let snapshot = |name: &str| Snapshot {
            list: vec![Adapter {
                name: name.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        app.tx
            .send(Event::Read(2, Ok(snapshot("current")), "12:00:01".into()))
            .unwrap();
        app.tx
            .send(Event::Read(1, Ok(snapshot("old")), "12:00:00".into()))
            .unwrap();
        assert!(unsafe { app.receive(null_mut()) });
        assert_eq!(app.current().unwrap().name, "current");
        assert!(!app.reading);
    }
}
