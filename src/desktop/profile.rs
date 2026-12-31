use super::*;

impl App {
    pub(super) unsafe fn edit_profile(&mut self, h: HWND) {
        let Some(a) = self.current() else {
            self.c
                .alert(h, self.c.text("请先选择网卡。", "Select an adapter first."));
            return;
        };
        if self.c.watch_guid == a.guid {
            self.c.alert(
                h,
                self.c.text(
                    "请先关闭这张网卡的自动回退，再修改地址。",
                    "Turn off failover for this adapter before editing addresses.",
                ),
            );
            return;
        }
        let Some(p) = self.c.addresses(h, a) else {
            return;
        };
        let mut next = self.c.clone();
        next.profiles.insert(a.guid.clone(), p);
        // Pin the displayed interface, even when the original choice was automatic.
        next.adapter.clone_from(&a.guid);
        if let Err(e) = next.save(&self.path) {
            self.c.alert(h, &e.to_string());
            return;
        }
        self.c = next;
        self.tab = 0;
        self.invalidate_read();
        self.refresh(h);
    }
}
