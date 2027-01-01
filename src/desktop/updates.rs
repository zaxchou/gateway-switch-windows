use super::*;
use crate::update::{self, Failure, Package, Staged};

pub(super) const TIMER: usize = 3;
pub(super) const TAB: usize = 6;
pub(super) const PROJECT: usize = 64;
pub(super) const STAR: usize = 65;

// Only navigate to this project's HTTPS page. The text fragment asks
// supporting browsers to highlight Star. GitHub handles authentication and the actual click.
fn project_url(id: usize) -> Option<&'static str> {
    match id {
        PROJECT => Some(env!("CARGO_PKG_REPOSITORY")),
        STAR => Some(concat!(env!("CARGO_PKG_REPOSITORY"), "#:~:text=Star")),
        _ => None,
    }
}

const DAY: u32 = 86_400_000;

#[derive(Default, PartialEq, Debug)]
enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Deferred,
    Error(Failure),
}

#[derive(Default)]
pub(super) struct Updates {
    status: Status,
    available: Option<Package>,
    generation: u64,
    working: bool,
    pub(super) restarting: bool,
}

pub(super) enum ResultEvent {
    Checked(Result<Option<Package>, Failure>),
    Downloaded(Result<Staged, Failure>),
}

impl Updates {
    pub(super) fn rows(&self, c: &Settings) -> (String, String, String) {
        let tr = |zh, en| c.text(zh, en);
        let hint = match self.status {
            Status::Idle => tr("来源 · GitHub Releases", "Source · GitHub Releases"),
            Status::Checking => tr("正在连接 GitHub…", "Contacting GitHub…"),
            Status::Current => tr("未发现更高版本", "No newer release found"),
            Status::Available => tr("发现新版本", "Update available"),
            Status::Downloading => tr("正在下载并校验…", "Downloading and verifying…"),
            Status::Deferred => tr("网关保护中，已推迟安装", "Waiting for gateway protection"),
            Status::Error(Failure::Invalid) => {
                tr("版本或文件校验失败", "Release verification failed")
            }
            Status::Error(Failure::Network) => tr(
                "无法访问 GitHub，请稍后重试",
                "GitHub unavailable. Try again later.",
            ),
            Status::Error(Failure::Install) => tr(
                "安装失败，请检查目录权限和备份",
                "Check folder permissions and backup",
            ),
        };
        let (label, action) = if let Some(pkg) = &self.available {
            let kind = if pkg.preview {
                tr("预发布版", "Preview")
            } else {
                tr("正式版", "Stable")
            };
            (
                format!("{kind}  {}", pkg.tag),
                tr("安装并重启", "Install & restart"),
            )
        } else {
            (
                tr("软件更新", "Software updates").into(),
                tr("检查更新", "Check now"),
            )
        };
        (
            hint.into(),
            label,
            if self.working {
                tr("请稍候…", "Please wait…")
            } else {
                action
            }
            .into(),
        )
    }
}

impl App {
    pub(super) unsafe fn open_project(&self, h: HWND, id: usize) {
        let Some(url) = project_url(id).filter(|_| self.tab == TAB) else {
            return;
        };
        let url_w = wide(url);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            hwnd: h,
            fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpVerb: windows_sys::w!("open"),
            lpFile: url_w.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..zeroed()
        };
        let initialized = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let opened = ShellExecuteExW(&mut info) != 0;
        if initialized {
            CoUninitialize();
        }
        if !opened {
            self.c.info(
                h,
                self.c.text("无法打开浏览器", "Could not open browser"),
                &format!(
                    "{}\n{url}",
                    self.c.text(
                        "请复制链接到浏览器中打开。",
                        "Copy this link into your browser."
                    )
                ),
            );
        }
    }

    pub(super) unsafe fn schedule_updates(&mut self, h: HWND, delay: u32) {
        KillTimer(h, TIMER);
        if self.c.check_updates && SetTimer(h, TIMER, delay, None) == 0 {
            self.record(
                self.c
                    .text("无法启动更新计时器", "Could not schedule update checks")
                    .into(),
            );
        }
    }
    pub(super) unsafe fn update_preferences(&mut self, h: HWND, id: usize) {
        let mut c = self.c.clone();
        match id {
            61 => {
                c.check_updates = !c.check_updates;
                if !c.check_updates {
                    c.auto_install = false;
                }
            }
            62 => {
                c.auto_install = !c.auto_install;
                if c.auto_install {
                    c.check_updates = true;
                }
            }
            63 => c.preview_updates = !c.preview_updates,
            _ => return,
        }
        if c.auto_install && (id == 62 || (id == 63 && c.preview_updates)) {
            let text=c.text("每天从 GitHub 检查更新，核对 SHA-256 后自动安装并重启。程序未签名，将沿用当前权限。若开启预发布版，也会自动安装预发布版。是否继续？",
                "Check GitHub daily, verify SHA-256, install and restart automatically with current privileges. Builds are unsigned. Previews will also install if enabled. Continue?");
            if !c.confirm(
                h,
                c.text("开启自动安装？", "Enable automatic updates?"),
                text,
                c.text("确认开启", "Enable"),
            ) {
                return;
            }
        }
        if let Err(e) = c.save(&self.path) {
            self.c.alert(h, &e.to_string());
            return;
        }
        self.c = c;
        // An in-flight worker can finish but its result no longer authorizes installation.
        self.updates.generation += 1;
        self.updates.available = None;
        self.updates.status = Status::Idle;
        self.schedule_updates(h, 75_000);
    }

    pub(super) unsafe fn check_update(&mut self, h: HWND, scheduled: bool) {
        if scheduled {
            if !self.c.check_updates {
                return;
            }
            self.schedule_updates(h, DAY);
            // While waiting for failback, retry the local guard only. Refresh
            // the feed once protection is idle, before downloading anything.
            if self.updates.status == Status::Deferred
                && self.c.auto_install
                && self.defer_install(h, true)
            {
                return;
            }
        }
        if self.updates.working {
            return;
        }
        if !scheduled {
            if let Some(pkg) = &self.updates.available {
                let msg=self.c.text("从 GitHub 下载并核对 SHA-256 后安装，随后重启本程序。程序未签名，将沿用当前权限。是否继续？",
                    "Download from GitHub, verify SHA-256, install and restart with current privileges? This build is unsigned.");
                if self.c.confirm(
                    h,
                    &format!("Gateway Switch {}", pkg.tag),
                    msg,
                    self.c.text("安装并重启", "Install & restart"),
                ) {
                    self.begin_download(h, false);
                }
                return;
            }
        }
        let previews = self.c.preview_updates;
        let id = self.updates.generation;
        self.updates.working = true;
        self.updates.available = None;
        self.updates.status = Status::Checking;
        self.spawn(h, move || {
            Event::Update(id, scheduled, ResultEvent::Checked(update::check(previews)))
        });
    }

    unsafe fn defer_install(&mut self, h: HWND, scheduled: bool) -> bool {
        if !self.busy && !self.protecting_gateway() {
            return false;
        }
        self.updates.status = Status::Deferred;
        if scheduled && self.c.auto_install {
            self.schedule_updates(h, 313_000);
        }
        true
    }
    unsafe fn begin_download(&mut self, h: HWND, scheduled: bool) {
        if self.defer_install(h, scheduled) {
            return;
        }
        let Some(pkg) = self.updates.available.clone() else {
            return;
        };
        let id = self.updates.generation;
        self.updates.working = true;
        self.updates.status = Status::Downloading;
        self.spawn(h, move || {
            Event::Update(
                id,
                scheduled,
                ResultEvent::Downloaded(update::download(&pkg)),
            )
        });
    }

    pub(super) unsafe fn update_received(
        &mut self,
        h: HWND,
        id: u64,
        scheduled: bool,
        event: ResultEvent,
    ) {
        self.updates.working = false;
        if self.updates.generation != id {
            return;
        }
        match event {
            ResultEvent::Checked(Ok(None)) => self.updates.status = Status::Current,
            ResultEvent::Checked(Ok(Some(pkg))) => {
                let tag = pkg.tag.clone();
                self.updates.available = Some(pkg);
                self.updates.status = Status::Available;
                if scheduled && self.c.auto_install {
                    self.begin_download(h, true);
                } else if scheduled {
                    self.watch.notice.get_or_insert_with(|| {
                        format!("{} {tag}", self.c.text("发现新版本", "Update available"))
                    });
                }
            }
            ResultEvent::Downloaded(Ok(staged)) => {
                if self.defer_install(h, scheduled) {
                    return;
                }
                match staged.install(!foreground(h)) {
                    Ok(()) => self.updates.restarting = true,
                    Err(e) => self.update_error(e),
                }
            }
            ResultEvent::Checked(Err(e)) | ResultEvent::Downloaded(Err(e)) => self.update_error(e),
        }
    }
    fn update_error(&mut self, e: Failure) {
        self.updates.status = Status::Error(e);
        self.updates.available = None;
        let msg = self.updates.rows(&self.c).0;
        if e != Failure::Network {
            self.watch.notice.get_or_insert(msg.clone());
        }
        self.record(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_links_only_navigate_to_the_public_repository() {
        let repo = "https://github.com/zaxchou/gateway-switch-windows";
        assert_eq!(project_url(PROJECT), Some(repo));
        assert_eq!(
            project_url(STAR).unwrap().split_once('#'),
            Some((repo, ":~:text=Star"))
        );
        assert_eq!(project_url(60), None);
        assert_eq!(project_url(usize::MAX), None);
    }

    fn package() -> Package {
        Package {
            tag: "v8.2.1".into(),
            hash: String::new(),
            size: 1,
            preview: true,
        }
    }
    #[test]
    fn notification_only_keeps_the_package_without_starting_a_download() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.c.check_updates = true;
        unsafe {
            app.update_received(
                null_mut(),
                0,
                true,
                ResultEvent::Checked(Ok(Some(package()))),
            );
        }
        assert_eq!(app.updates.status, Status::Available);
        assert!(app.watch.notice.unwrap().contains("v8.2.1"));
        assert!(!app.updates.working && !app.updates.restarting);
    }

    #[test]
    fn preferences_invalidate_results_and_manual_checks_never_install() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        assert!(!app.c.auto_install && !app.c.check_updates);
        app.c.auto_install = true;
        app.c.check_updates = true;
        app.updates.generation = 1;
        unsafe {
            app.update_received(
                null_mut(),
                0,
                true,
                ResultEvent::Checked(Ok(Some(package()))),
            );
            assert_eq!(app.updates.status, Status::Idle);
            app.update_received(
                null_mut(),
                1,
                false,
                ResultEvent::Checked(Ok(Some(package()))),
            );
            assert_eq!(app.updates.status, Status::Available);
            assert!(!app.updates.working);
            app.busy = true;
            app.begin_download(null_mut(), false);
            assert_eq!(app.updates.status, Status::Deferred);
        }
        app.tab = TAB;
        app.update();
        VIEW.with_borrow(|v| assert!(v.rows[1].1.contains("v8.2.1") && v.checked.contains(&62)));
    }
}
