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
impl App {
    pub(super) fn new(c: Settings, path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            login: Login::Unknown,
            c,
            path,
            tab: 0,
            watch: watch::Watch::default(),
            sample: (Instant::now(), 0),
            stats: String::new(),
            snapshot: Snapshot::default(),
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
        if self.log.len() >= 100 {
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
        let c = self.c.clone();
        self.spawn(h, move || Event::Read(id, win::read(&c)));
    }
    pub(super) fn invalidate_read(&mut self) {
        self.generation += 1;
        self.reading = false;
        self.snapshot.gateway = Probe::Skipped;
        self.snapshot.internet = Probe::Skipped;
    }
    pub(super) unsafe fn receive(&mut self, h: HWND) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Read(id, result) => {
                    if id != self.generation {
                        continue;
                    }
                    changed = true;
                    self.reading = false;
                    self.last = Instant::now();
                    self.failed = result.is_err();
                    self.snapshot = result.unwrap_or_else(|e| {
                        self.record(e.to_string());
                        Snapshot::default()
                    });
                }
                Event::Checked(id, time, result, adapter) => {
                    if let Some((a, profile)) = self.checked(id, time, result, adapter) {
                        self.spawn(h, move || Event::Applied(apply::fallback(&a, profile)));
                    }
                    changed = true;
                }
                Event::Applied(result) => {
                    changed = true;
                    self.busy = false;
                    let tr = |z, e| self.c.text(z, e);
                    let msg = match result {
                        Ok(()) => tr("已应用并回读确认", "Applied and verified"),
                        Err(Failure::Denied) => tr(
                            "未获得管理员权限，未执行切换",
                            "Administrator approval was not granted.",
                        ),
                        Err(Failure::Changed) => tr(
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
                    let automatic = self.finish_automatic(result.is_ok(), msg);
                    if !automatic {
                        self.record(msg.into());
                    }
                    self.snapshot = Snapshot::default();
                    self.refresh(h);
                    if result.is_err() && !automatic {
                        reveal(h);
                        alert(h, msg)
                    }
                }
            }
        }
        changed
    }
    pub(super) fn update(&self) {
        let c = &self.c;
        let tr = |z, e| c.text(z, e);
        let a = self.current();
        let profile = a.and_then(|a| c.profile(&a.guid));
        let follow = a.is_some_and(|a| c.follow(&a.guid));
        let gw = ip(a.and_then(Adapter::gateway));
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
        let probe = |p| match p {
            Probe::Skipped => "—".to_string(),
            Probe::NoReply => tr("无响应", "No reply").to_string(),
            Probe::Reply(0) => "< 1 ms".to_string(),
            Probe::Reply(ms) => format!("{ms} ms"),
        };
        let mut rows = vec![];
        let mut row = |id, label: &str, value: String| rows.push((id, label.to_owned(), value));
        let warning = matches!(self.snapshot.gateway, Probe::NoReply);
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
                row(31, tr("启动时隐藏窗口", "Start in tray"), String::new());
                row(32, tr("关闭时退出应用", "Quit on close"), String::new());
                row(33, tr("深色模式", "Dark mode"), String::new());
                row(34, "语言  /  Language", tr("简体中文", "English").into());
            }
            watch::TAB => {
                hint = self.watch_status().into();
                let on = !c.watch_guid.is_empty();
                row(
                    50,
                    tr("故障自动回退", "Automatic failover"),
                    if on {
                        tr("托盘中持续监测", "Active in tray")
                    } else {
                        tr("开启时需管理员权限", "Requires administrator")
                    }
                    .into(),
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
                    0,
                    tr("触发条件", "Trigger"),
                    tr("旁路网关连续 3 次检测失败", "3 failed checks on alternate").into(),
                );
                row(
                    0,
                    tr("回退网关和 DNS", "Backup gateway & DNS"),
                    (if on {
                        c.profile(&c.watch_guid)
                    } else {
                        profile
                    })
                    .map_or_else(
                        || tr("请先设置地址", "Set up addresses first").into(),
                        |p| format!("{}  ·  {}", p.main, tr("主路由", "Main router")),
                    ),
                );
            }
            _ => {
                hint = "ICMP   ·   IPv4".into();
                row(
                    0,
                    tr("网关延迟", "Gateway latency"),
                    probe(self.snapshot.gateway),
                );
                row(
                    0,
                    &format!("{}  {PING_TARGET}", tr("外网", "Internet")),
                    probe(self.snapshot.internet),
                );
                row(
                    42,
                    tr("自动刷新", "Auto refresh"),
                    tr("每 6 秒", "Every 6 seconds").into(),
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
        VIEW.with_borrow_mut(|v| {
            v.english = c.english;
            v.dark = c.dark;
            v.tab = self.tab;
            v.active = a.is_some_and(|a| a.up && a.ip().is_some()) && !warning;
            v.title = if warning && !self.busy {
                format!(
                    "{}   ·   {}",
                    a.map_or("", |a| a.name.as_str()),
                    tr("网关未响应", "No gateway reply")
                )
            } else if let Some(a) = a {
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
            v.detail = self.title().into();
            v.signal = if let Some(a) = a {
                format!(
                    "IPv4  {}    ·    {}  {gw}",
                    ip(a.ip()),
                    tr("网关", "Gateway")
                )
            } else if self.failed {
                tr("请查看诊断日志", "Check the activity log").into()
            } else if c.adapter.is_empty() {
                auto.into()
            } else {
                tr(
                    "请重新连接或选择其他网卡",
                    "Reconnect or choose another adapter",
                )
                .into()
            };
            // The active mode describes Windows now. A saved DNS preference
            // only changes the plan for the next explicit switch.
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
                v.hint = tr("网关未响应 ICMP", "No ICMP reply from gateway").into();
            }
            v.checked = [
                (11, follow),
                (24, c.show_all),
                (31, c.hidden),
                (32, c.quit_on_close),
                (33, c.dark),
                (42, c.auto_refresh),
                (50, !c.watch_guid.is_empty()),
            ]
            .into_iter()
            .filter_map(|(id, on)| on.then_some(id))
            .collect();
            v.rows = rows;
            v.stats.clone_from(&self.stats);
            v.busy = self.busy;
            v.available = a.is_some();
        });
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
        if MessageBoxW(
            h,
            wide(&msg).as_ptr(),
            wide("Gateway Switch").as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES
        {
            return;
        }
        self.invalidate_read();
        self.watch.invalidate();
        self.busy = true;
        self.record(format!("{target}    {}", summary.replace('\n', "   ")));
        self.spawn(h, move || Event::Applied(apply::request(&a, plan)));
    }

    pub(super) unsafe fn act(&mut self, h: HWND, id: usize) -> bool {
        if !action_enabled(id, self.busy, self.current().is_some()) {
            return true;
        }
        let mut next = self.c.clone();
        let english = self.c.english;
        let tr = |z, e| if english { e } else { z };
        match id {
            1..=4 => {
                self.tab = id - 1;
                if self.tab == 2 {
                    self.login = startup::status(!self.c.watch_guid.is_empty());
                }
            }
            7 => self.tab = watch::TAB,
            8 => self.edit_profile(h),
            50 => return self.toggle_watch(h),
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
            5 => self.refresh(h),
            6 => return false,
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
            12..=14 => self.switch(h, modes()[id - 12].1),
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
                        self.tab = watch::TAB;
                        alert(
                            h,
                            tr(
                                "请先开启「故障自动回退」并授权，再回到偏好设置选择管理员启动。",
                                "Enable failover first, then choose Administrator in Preferences.",
                            ),
                        );
                        return true;
                    }
                    let msg = tr("将当前版本复制到 Program Files，并为当前账户创建登录计划任务。每次登录都将以管理员身份启动整个程序，无需再次确认。不会保存密码。\n\n在这里选择「关闭」可删除任务。是否继续？",
                        "Copy this version to Program Files and register a sign-in task for this user? The app will run as administrator at each sign-in without another prompt. No password is saved. Choose Off to remove the task.");
                    if MessageBoxW(
                        h,
                        wide(msg).as_ptr(),
                        wide("Gateway Switch").as_ptr(),
                        MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
                    ) != IDYES
                    {
                        return true;
                    }
                }
                let result = startup::set(mode, watching);
                self.login = startup::status(watching);
                if let Err(e) = result {
                    alert(
                        h,
                        &format!(
                            "{}\n{e}",
                            tr(
                                "启动项修改失败，请检查任务计划程序。",
                                "Could not change startup. Check Task Scheduler."
                            )
                        ),
                    );
                } else if self.login != mode {
                    alert(
                        h,
                        tr(
                            "未能验证启动项，请检查任务计划程序。",
                            "Could not verify startup. Check Task Scheduler.",
                        ),
                    );
                }
            }
            31 => next.hidden = !next.hidden,
            32 => next.quit_on_close = !next.quit_on_close,
            33 => next.dark = !next.dark,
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
                    alert(h,&format!("{}   #{}\n{}\n{}\n\nIPv4    {ips}\nDHCP    {}\n{}    {}\nDNS    {}\n{}    {}",
                        a.name,a.index,a.desc,a.guid,if a.dhcp{tr("开启","On")}else{tr("关闭","Off")},
                        tr("网关","Gateway"),addr(&a.gateways),addr(&a.dns),
                        tr("系统出口地址","System source IP"),ip(self.snapshot.outgoing)));
                } else {
                    alert(h, tr("请先选择网卡", "Choose an adapter first"))
                }
            }
            44 => {
                if self.log.is_empty() {
                    alert(h, tr("本次运行暂无操作", "No activity this session"))
                } else {
                    alert(h, &self.log[self.log.len().saturating_sub(12)..].join("\n"))
                }
            }
            _ => (),
        }
        if matches!(id, 10 | 11 | 24 | 31..=34 | 42 | 51) {
            if let Err(e) = next.save(&self.path) {
                alert(
                    h,
                    &format!("{}\n{e}", tr("偏好未保存", "Could not save preferences")),
                );
                return true;
            }
            self.c = next;
            if id == 51 {
                self.schedule(h);
            }
            if id == 33 {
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

    #[test]
    fn exit_and_refresh_are_disabled_while_applying() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        for busy in [true, false] {
            app.busy = busy;
            app.update();
            assert_eq!(panel::hit(70, 544), if busy { 0 } else { 6 });
            assert_eq!(panel::hit(275, 165), if busy { 0 } else { 5 });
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
            .send(Event::Read(2, Ok(snapshot("current"))))
            .unwrap();
        app.tx.send(Event::Read(1, Ok(snapshot("old")))).unwrap();
        assert!(unsafe { app.receive(null_mut()) });
        assert_eq!(app.current().unwrap().name, "current");
        assert!(!app.reading);
    }
}
