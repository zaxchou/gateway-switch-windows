use crate::state::Profile;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct PendingReturn {
    pub guid: String,
    pub profile: Profile,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    // Legacy setting remains the default for newly discovered adapters.
    pub dns_follow_gateway: bool,
    pub dns_by_adapter: BTreeMap<String, bool>,
    pub adapter: String,
    pub profiles: BTreeMap<String, Profile>,
    pub show_all: bool,
    pub auto_refresh: bool,
    pub check_updates: bool,
    pub auto_install: bool,
    pub preview_updates: bool,
    // Empty until the user opts in. This is independent of automatic selection.
    pub watch_guid: String,
    pub watch_name: String,
    pub watch_seconds: u32,
    pub auto_return: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_return: Option<PendingReturn>,
    pub english: bool,
    pub dark: bool,
    pub hidden: bool,
    pub quit_on_close: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dns_follow_gateway: false,
            dns_by_adapter: BTreeMap::new(),
            adapter: String::new(),
            profiles: BTreeMap::new(),
            show_all: false,
            auto_refresh: true,
            check_updates: false,
            auto_install: false,
            preview_updates: true,
            watch_guid: String::new(),
            watch_name: String::new(),
            watch_seconds: crate::failover::DEFAULT_INTERVAL,
            auto_return: false,
            pending_return: None,
            english: false,
            dark: true,
            hidden: true,
            quit_on_close: false,
            extra: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn text<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.english {
            en
        } else {
            zh
        }
    }

    pub fn profile(&self, guid: &str) -> Option<Profile> {
        self.profiles
            .get(guid)
            .copied()
            .filter(|p| !guid.is_empty() && p.valid())
    }

    pub fn follow(&self, guid: &str) -> bool {
        self.dns_by_adapter
            .get(guid)
            .copied()
            .unwrap_or(self.dns_follow_gateway)
    }

    pub fn load(path: &Path, english: bool) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => {
                let mut c: Self = serde_json::from_slice(&bytes)?;
                c.auto_install &= c.check_updates;
                c.watch_seconds = crate::failover::interval(c.watch_seconds);
                if c.profile(&c.watch_guid).is_none() {
                    c.watch_guid.clear();
                    c.watch_name.clear();
                    c.auto_return = false;
                }
                if !c.auto_return
                    || c.pending_return.as_ref().is_some_and(|r| {
                        r.guid != c.watch_guid || c.profile(&r.guid) != Some(r.profile)
                    })
                {
                    c.pending_return = None;
                }
                Ok(c)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self {
                english,
                ..Self::default()
            }),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        // Never follow a pre-existing temporary file when running elevated.
        use std::io::Write;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            drop(file);
            // Readers and antivirus scanners can briefly block replacement on Windows.
            #[cfg(windows)]
            for _ in 0..4 {
                match fs::rename(&tmp, path) {
                    Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                        std::thread::sleep(std::time::Duration::from_millis(20))
                    }
                    result => return result,
                }
            }
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_in_tray_defaults_on_and_respects_saved_choices() {
        let root = std::env::temp_dir().join(format!("gateway-tray-{}", std::process::id()));
        let path = root.join("settings.json");
        assert!(Settings::load(&path, false).unwrap().hidden);
        fs::create_dir_all(&root).unwrap();
        fs::write(&path, br#"{"quit_on_close":true}"#).unwrap();
        let mut settings = Settings::load(&path, false).unwrap();
        assert!(settings.hidden);
        for hidden in [false, true] {
            settings.hidden = hidden;
            settings.save(&path).unwrap();
            let saved = Settings::load(&path, false).unwrap();
            assert_eq!(saved.hidden, hidden);
            assert!(saved.quit_on_close && saved.watch_guid.is_empty());
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn legacy_migration_and_isolation() {
        let root = std::env::temp_dir().join(format!("gateway-settings-{}", std::process::id()));
        let p = root.join("settings.json");
        assert!(Settings::load(&p, true).unwrap().english);
        fs::create_dir_all(&root).unwrap();
        fs::write(&p, br#"{"dns_follow_gateway":true,"legacy":7}"#).unwrap();
        let mut c = Settings::load(&p, true).unwrap();
        assert!(c.follow("a") && c.auto_refresh);
        assert!(c.watch_guid.is_empty());
        assert!(!c.check_updates && !c.auto_install && c.preview_updates);
        c.check_updates = true;
        c.auto_install = true;
        c.preview_updates = false;
        assert_eq!(c.watch_seconds, 30);
        assert!(!c.auto_return && c.pending_return.is_none());
        c.watch_guid = "lan".into();
        c.save(&p).unwrap();
        assert!(Settings::load(&p, false).unwrap().watch_guid.is_empty());
        c.profiles.insert("lan".into(), crate::state::EXAMPLE);
        assert!(c.profile("wifi").is_none());
        c.watch_seconds = 60;
        c.dns_by_adapter.insert("a".into(), false);
        let existing = p.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&existing, "keep").unwrap();
        assert!(c.save(&p).is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"keep");
        fs::remove_file(existing).unwrap();
        c.save(&p).unwrap();
        let c = Settings::load(&p, false).unwrap();
        assert!(!c.follow("a") && c.follow("b"));
        assert!(c.check_updates && c.auto_install && !c.preview_updates);
        assert_eq!((c.watch_guid.as_str(), c.watch_seconds), ("lan", 60));
        assert_eq!(c.extra["legacy"], 7);
        let mut c = c;
        c.auto_return = true;
        c.pending_return = Some(PendingReturn {
            guid: "lan".into(),
            profile: crate::state::EXAMPLE,
        });
        c.save(&p).unwrap();
        assert!(Settings::load(&p, false).unwrap().pending_return.is_some());
        c.profiles.get_mut("lan").unwrap().prefix = 25;
        c.save(&p).unwrap();
        assert!(Settings::load(&p, false).unwrap().pending_return.is_none());
        assert_eq!(c.text("中", "EN"), "中");
        fs::write(&p, "{").unwrap();
        assert!(Settings::load(&p, false).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "{");
        fs::remove_file(p).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
