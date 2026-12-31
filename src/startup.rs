// The only privileged startup action is this application's protected copy,
// running in the interactive session of the administrator who opted in.
use crate::registry::{self, Login};
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows::{
    core::{Interface, BSTR, HRESULT, PWSTR},
    Win32::{
        Foundation::{VARIANT_FALSE, VARIANT_TRUE},
        System::{Com::*, TaskScheduler::*, Variant::VARIANT},
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, LookupAccountNameW, TokenUser,
        PSID, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    UI::Shell::{FOLDERID_ProgramFiles, IsUserAnAdmin, SHGetKnownFolderPath},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SOURCE: &str = "GatewaySwitchNative.Failover";
pub const ARG: &str = "--watch-login";

pub fn user_sid() -> io::Result<String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        // TOKEN_USER followed by the inline SID, aligned for pointer access.
        let mut data = [0usize; 32];
        let mut bytes = 0;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            data.as_mut_ptr().cast(),
            size_of_val(&data) as u32,
            &mut bytes,
        );
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        sid_text(sid)
    }
}

unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut value = null_mut();
    if ConvertSidToStringSidW(sid, &mut value) == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = PWSTR(value).to_string();
    LocalFree(value.cast());
    text.map_err(io::Error::other)
}

// Task Scheduler may canonicalize a SID into a local or domain account name.
// Resolve both forms back to the same identity before accepting the task.
fn matches_user(user: &BSTR, expected: &str) -> io::Result<bool> {
    if user == expected {
        return Ok(true);
    }
    if user.is_empty() || user.contains(&0) {
        return Ok(false);
    }
    let mut sid = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut len = SECURITY_MAX_SID_SIZE;
    let mut domain = [0u16; 256];
    let mut domain_len = domain.len() as u32;
    let mut kind = 0;
    unsafe {
        if LookupAccountNameW(
            std::ptr::null(),
            user.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(sid_text(sid.as_mut_ptr().cast())? == expected)
    }
}

fn program_files() -> Result<PathBuf> {
    unsafe {
        let mut value = null_mut();
        HRESULT(SHGetKnownFolderPath(
            &FOLDERID_ProgramFiles,
            0,
            null_mut(),
            &mut value,
        ))
        .ok()?;
        let path = PWSTR(value).to_string();
        CoTaskMemFree(Some(value.cast()));
        Ok(PathBuf::from(path?))
    }
}

pub(crate) fn plain(path: &Path, directory: bool) -> io::Result<()> {
    let m = path.symlink_metadata()?;
    const REPARSE_POINT: u32 = 0x400;
    if m.file_attributes() & REPARSE_POINT != 0 || m.is_dir() != directory {
        return Err(io::Error::other("Unexpected file or reparse point"));
    }
    Ok(())
}

// Create a fresh file under Program Files so it inherits that directory's
// permissions. Never copy ACLs from a portable installation or follow a link.
fn install(source: &Path, dest: &Path) -> io::Result<()> {
    let dir = dest.parent().unwrap();
    match fs::create_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        other => other?,
    }
    plain(dir, true)?;
    if dest.try_exists()? {
        plain(dest, false)?;
        if source == dest || fs::read(source)? == fs::read(dest)? {
            return Ok(());
        }
    }
    let temp = dest.with_extension(format!("{}.tmp", std::process::id()));
    let mut output = fs::File::create_new(&temp)?;
    let result = (|| {
        io::copy(&mut fs::File::open(source)?, &mut output)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Scheduler {
    service: ITaskService,
    root: ITaskFolder,
    name: BSTR,
    sid: String,
    exe: PathBuf,
    _com: Apartment,
}

impl Scheduler {
    fn open() -> Result<Self> {
        unsafe {
            if IsUserAnAdmin() == 0 {
                return Err("Administrator access required".into());
            }
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let com = Apartment;
            let sid = user_sid()?;
            let exe = program_files()?
                .join(format!("Gateway Switch - {sid}"))
                .join("gateway-switch.exe");
            let name = BSTR::from(format!("Gateway Switch - {sid}"));
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty)?;
            let root = service.GetFolder(&BSTR::from(r"\"))?;
            Ok(Self {
                service,
                root,
                name,
                sid,
                exe,
                _com: com,
            })
        }
    }

    fn existing(&self) -> Result<Option<IRegisteredTask>> {
        unsafe {
            match self.root.GetTask(&self.name) {
                Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND) => Ok(None),
                Err(e) => Err(e.into()),
                Ok(task) => {
                    let mut source = BSTR::new();
                    task.Definition()?.RegistrationInfo()?.Source(&mut source)?;
                    if source != SOURCE {
                        return Err("Task name already in use".into());
                    }
                    Ok(Some(task))
                }
            }
        }
    }

    fn valid(&self, task: &IRegisteredTask) -> Result<bool> {
        unsafe {
            let definition = task.Definition()?;
            let actions = definition.Actions()?;
            let triggers = definition.Triggers()?;
            let (mut ac, mut tc) = (0, 0);
            actions.Count(&mut ac)?;
            triggers.Count(&mut tc)?;
            if !task.Enabled()?.as_bool() || ac != 1 || tc != 1 {
                return Ok(false);
            }
            let exec: IExecAction = actions.get_Item(1)?.cast()?;
            let trigger: ILogonTrigger = triggers.get_Item(1)?.cast()?;
            let mut enabled = VARIANT_FALSE;
            trigger.Enabled(&mut enabled)?;
            let (mut path, mut args) = (BSTR::new(), BSTR::new());
            exec.Path(&mut path)?;
            exec.Arguments(&mut args)?;
            let mut level = TASK_RUNLEVEL_LUA;
            let mut logon = TASK_LOGON_NONE;
            definition.Principal()?.RunLevel(&mut level)?;
            definition.Principal()?.LogonType(&mut logon)?;
            let (mut owner, mut login) = (BSTR::new(), BSTR::new());
            definition.Principal()?.UserId(&mut owner)?;
            trigger.UserId(&mut login)?;
            Ok(enabled.as_bool()
                && matches_user(&owner, &self.sid)?
                && matches_user(&login, &self.sid)?
                && level == TASK_RUNLEVEL_HIGHEST
                && logon == TASK_LOGON_INTERACTIVE_TOKEN
                && args == ARG
                && Path::new(&path.to_string()) == self.exe
                && plain(self.exe.parent().unwrap(), true).is_ok()
                && plain(&self.exe, false).is_ok())
        }
    }

    fn definition(&self) -> Result<ITaskDefinition> {
        let exe = self.exe.to_str().ok_or("Invalid program path")?;
        if exe.contains('%') {
            return Err("Unsupported program path".into());
        }
        let sid = BSTR::from(self.sid.as_str());
        unsafe {
            let task = self.service.NewTask(0)?;
            let info = task.RegistrationInfo()?;
            info.SetSource(&BSTR::from(SOURCE))?;
            info.SetDescription(&BSTR::from(
                "Gateway Switch - automatic IPv4 failover at sign-in",
            ))?;
            let principal = task.Principal()?;
            principal.SetUserId(&sid)?;
            principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
            principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
            let trigger: ILogonTrigger = task.Triggers()?.Create(TASK_TRIGGER_LOGON)?.cast()?;
            trigger.SetUserId(&sid)?;
            trigger.SetEnabled(VARIANT_TRUE)?;
            let settings = task.Settings()?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
            settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;
            settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)?;
            let action: IExecAction = task.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
            action.SetPath(&BSTR::from(exe))?;
            action.SetArguments(&BSTR::from(ARG))?;
            action
                .SetWorkingDirectory(&BSTR::from(self.exe.parent().unwrap().to_str().unwrap()))?;

            Ok(task)
        }
    }

    fn enable(&self) -> Result<()> {
        let previous = self.existing()?;
        let task = self.definition()?;
        install(&std::env::current_exe()?, &self.exe)?;
        unsafe {
            let flags = if previous.is_some() {
                TASK_UPDATE
            } else {
                TASK_CREATE
            };
            let saved = self.root.RegisterTaskDefinition(
                &self.name,
                &task,
                flags.0 | TASK_DONT_ADD_PRINCIPAL_ACE.0,
                &VARIANT::from(self.sid.as_str()),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::from("D:P(A;;FA;;;SY)(A;;FA;;;BA)"),
            )?;
            finish_registration(
                previous.is_none(),
                self.valid(&saved),
                || Ok(registry::set_login(false)?),
                || Ok(self.root.DeleteTask(&self.name, 0)?),
            )
        }
    }

    fn remove(&self) -> Result<()> {
        if self.existing()?.is_some() {
            unsafe {
                self.root.DeleteTask(&self.name, 0)?;
            }
        }
        Ok(())
    }
}

// Keep the existing Run entry until the new sign-in task has been read back.
// Roll back only a task created by this operation, never delete an older task.
fn finish_registration(
    created: bool,
    verified: Result<bool>,
    clear_run: impl FnOnce() -> Result<()>,
    undo_create: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let result = verified.and_then(|valid| {
        if !valid {
            return Err("Task verification failed".into());
        }
        clear_run()
    });
    if result.is_err() && created {
        undo_create()?;
    }
    result
}

pub fn status(watching: bool) -> Login {
    if !watching || unsafe { IsUserAnAdmin() } == 0 {
        return registry::login();
    }
    let inspect = || -> Result<Login> {
        let scheduler = Scheduler::open()?;
        if let Some(task) = scheduler.existing()? {
            return Ok(
                if scheduler.valid(&task)? && registry::login() == Login::Off {
                    Login::Admin
                } else {
                    Login::Repair
                },
            );
        }
        Ok(registry::login())
    };
    inspect().unwrap_or(Login::Unknown)
}

pub fn remove_admin() -> Result<()> {
    Scheduler::open()?.remove()
}

pub fn set(mode: Login, watching: bool) -> Result<()> {
    match mode {
        Login::Admin if watching => Scheduler::open()?.enable(),
        Login::On | Login::Off => {
            if watching {
                remove_admin()?;
            }
            registry::set_login(mode == Login::On)?;
            Ok(())
        }
        _ => Err("Enable failover first".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_keeps_old_startup_until_verified() {
        let mut rolled_back = false;
        let result = finish_registration(
            true,
            Ok(false),
            || panic!(),
            || {
                rolled_back = true;
                Ok(())
            },
        );
        assert!(result.is_err() && rolled_back);
        let mut undone = false;
        let result = finish_registration(
            true,
            Ok(true),
            || Err("registry".into()),
            || {
                undone = true;
                Ok(())
            },
        );
        assert!(result.is_err() && undone);
        assert!(finish_registration(false, Err("read".into()), || panic!(), || panic!()).is_err());
        assert!(finish_registration(true, Ok(true), || Ok(()), || panic!()).is_ok());
    }

    #[test]
    fn identity_and_protected_destination_come_from_windows() {
        let sid = user_sid().unwrap();
        assert!(sid.starts_with("S-1-"));
        assert!(matches_user(&BSTR::from(sid.as_str()), &sid).unwrap());
        assert!(!matches_user(&BSTR::new(), &sid).unwrap());
        assert!(sid[2..].chars().all(|c| c.is_ascii_digit() || c == '-'));
        assert!(program_files().unwrap().is_absolute());
        assert!(set(Login::Admin, false).is_err());
    }

    #[test]
    fn copy_install_updates_only_the_named_file() {
        let dir = std::env::temp_dir().join(format!("gateway-copy-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("便携版 test");
        let dest = dir.join("protected").join("gateway-switch.exe");
        fs::write(&source, "first").unwrap();
        install(&source, &dest).unwrap();
        install(&dest, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"first");
        fs::write(&source, "second").unwrap();
        install(&source, &dest).unwrap();
        assert!(install(&dir.join("missing"), &dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"second");
        assert!(install(&source, &dest.join("child")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires the Windows Task Scheduler service and an administrator session. Does not register a task"]
    fn build_sign_in_definition_without_registering_it() -> Result<()> {
        let scheduler = Scheduler::open()?;
        let task = scheduler.definition()?;
        unsafe {
            let mut user = BSTR::new();
            let trigger: ILogonTrigger = task.Triggers()?.get_Item(1)?.cast()?;
            trigger.UserId(&mut user)?;
            assert!(matches_user(&user, &scheduler.sid)?);
            let mut owner = BSTR::new();
            task.Principal()?.UserId(&mut owner)?;
            assert!(matches_user(&owner, &scheduler.sid)?);
            let mut args = BSTR::new();
            let action: IExecAction = task.Actions()?.get_Item(1)?.cast()?;
            action.Arguments(&mut args)?;
            assert_eq!(args.to_string(), ARG);
            let mut duration = BSTR::new();
            task.Settings()?.ExecutionTimeLimit(&mut duration)?;
            assert_eq!(duration.to_string(), "PT0S");
            let mut battery = VARIANT_TRUE;
            task.Settings()?.StopIfGoingOnBatteries(&mut battery)?;
            assert!(!battery.as_bool());
            task.Settings()?.DisallowStartIfOnBatteries(&mut battery)?;
            assert!(!battery.as_bool());
            let mut mode = TASK_LOGON_NONE;
            task.Principal()?.LogonType(&mut mode)?;
            assert_eq!(mode, TASK_LOGON_INTERACTIVE_TOKEN);
            let mut path = BSTR::new();
            action.Path(&mut path)?;
            assert_eq!(Path::new(&path.to_string()), scheduler.exe);
            let mut level = TASK_RUNLEVEL_LUA;
            task.Principal()?.RunLevel(&mut level)?;
            assert_eq!(level, TASK_RUNLEVEL_HIGHEST);
        }
        Ok(())
    }
}
