use super::*;

struct Editor<'a> {
    settings: &'a Settings,
    adapter: &'a Adapter,
    result: Option<Profile>,
    fallback: HFONT,
}

// The editor is modal. Its stack-owned state lives until DialogBoxParamW returns.
unsafe extern "system" fn dialog(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l);
        let e = &mut *(l as *mut Editor);
        if !e.settings.english && panel::chinese_menu_label(h) != "简体中文" {
            let height = -(GetDpiForWindow(h) as i32 * 14 / 96);
            e.fallback = CreateFontW(
                height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                0,
                0,
                wide("Noto Sans CJK SC").as_ptr(),
            );
            if !e.fallback.is_null() {
                for id in (201..=206).chain([IDOK, IDCANCEL]) {
                    SendDlgItemMessageW(h, id, WM_SETFONT, e.fallback as usize, 1);
                }
            }
        }
        let tr = |z, en| e.settings.text(z, en);
        let set = |id, s: &str| SetDlgItemTextW(h, id, wide(s).as_ptr());
        SetWindowTextW(
            h,
            wide(tr(
                "地址设置 · Gateway Switch",
                "Addresses · Gateway Switch",
            ))
            .as_ptr(),
        );
        set(
            201,
            &format!("{}    ·    #{}", e.adapter.name, e.adapter.index),
        );
        set(202, tr("本机静态 IPv4", "Static IPv4 address"));
        set(203, tr("前缀长度（1–30）", "Prefix length (1–30)"));
        set(204, tr("主路由", "Main router"));
        set(205, tr("旁路网关", "Alternate gateway"));
        set(
            206,
            tr(
                "请使用已为本机预留的地址。保存后，回到切换页确认应用。",
                "Use an address reserved for this PC. Saving does not apply network changes.",
            ),
        );
        set(IDOK, tr("保存", "Save"));
        set(IDCANCEL, tr("取消", "Cancel"));
        if let Some(p) = e.settings.profile(&e.adapter.guid) {
            set(301, &p.address.to_string());
            set(302, &p.prefix.to_string());
            set(303, &p.main.to_string());
            set(304, &p.alternate.to_string());
        } else if let Some((_, prefix)) = e.adapter.addresses.first() {
            set(302, &prefix.to_string());
        }
        return 1;
    }
    if msg == WM_CLOSE || (msg == WM_COMMAND && w as u16 as i32 == IDCANCEL) {
        EndDialog(h, 0);
        return 1;
    }
    if msg != WM_COMMAND || w as u16 as i32 != IDOK {
        return 0;
    }
    let get = |id| {
        let mut buf = [0u16; 64];
        let len = GetDlgItemTextW(h, id, buf.as_mut_ptr(), 64) as usize;
        if len == 63 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len]).trim().to_owned()
    };
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Editor;
    if ptr.is_null() {
        return 0;
    }
    if let Some(p) = Profile::parse(&get(301), &get(302), &get(303), &get(304)) {
        (*ptr).result = Some(p);
        EndDialog(h, 1);
    } else {
        alert(h,(*ptr).settings.text("请输入同一网段的三个不同 IPv4 主机地址，前缀为 1–30。请避开网络地址和广播地址。",
            "Use three distinct IPv4 hosts in one subnet, prefix 1–30. Avoid network and broadcast addresses."));
    }
    1
}

impl App {
    pub(super) unsafe fn edit_profile(&mut self, h: HWND) {
        let Some(a) = self.current() else {
            alert(h, self.c.text("请先选择网卡。", "Select an adapter first."));
            return;
        };
        if self.c.watch_guid == a.guid {
            alert(
                h,
                self.c.text(
                    "请先关闭这张网卡的自动回退，再修改地址。",
                    "Turn off failover for this adapter before editing addresses.",
                ),
            );
            return;
        }
        let mut editor = Editor {
            settings: &self.c,
            adapter: a,
            result: None,
            fallback: null_mut(),
        };
        let result = DialogBoxParamW(
            GetModuleHandleW(null()),
            101 as _,
            h,
            Some(dialog),
            &mut editor as *mut _ as isize,
        );
        if !editor.fallback.is_null() {
            DeleteObject(editor.fallback);
        }
        if result == -1 {
            alert(h, &std::io::Error::last_os_error().to_string());
            return;
        }
        let Some(p) = editor.result else {
            return;
        };
        let mut next = self.c.clone();
        next.profiles.insert(a.guid.clone(), p);
        // Pin the displayed interface, even when the original choice was automatic.
        next.adapter.clone_from(&a.guid);
        if let Err(e) = next.save(&self.path) {
            alert(h, &e.to_string());
            return;
        }
        self.c = next;
        self.tab = 0;
        self.invalidate_read();
        self.refresh(h);
    }
}
