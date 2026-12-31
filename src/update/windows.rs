use super::*;
use crate::{startup::plain, win::wide};
use std::{
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::{self, Command},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*, Networking::WinHttp::*, Security::Cryptography::*, Storage::FileSystem::*,
    System::Threading::*,
};

pub const CURRENT: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const REPO: &str = "zaxchou/gateway-switch-windows";
struct Http(*mut c_void);
impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
impl Http {
    fn new(handle: *mut c_void) -> Result<Self, Failure> {
        if handle.is_null() {
            Err(Failure::Network)
        } else {
            Ok(Self(handle))
        }
    }
    unsafe fn option(&self, key: u32, value: u32) -> bool {
        WinHttpSetOption(self.0, key, (&value as *const u32).cast(), 4) != 0
    }
}

// Only the asset download may follow GitHub's redirect to its HTTPS CDN.
fn get(host: &str, path: &str, limit: usize, redirects: bool) -> Result<Vec<u8>, Failure> {
    let started = Instant::now();
    unsafe {
        let agent = wide(&format!("Gateway-Switch/{CURRENT}"));
        let session = Http::new(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 10000) == 0 {
            return Err(Failure::Network);
        }
        let conn = Http::new(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
        let req = Http::new(WinHttpOpenRequest(
            conn.0,
            windows_sys::w!("GET"),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        ))?;
        let policy = if redirects {
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP
        } else {
            WINHTTP_OPTION_REDIRECT_POLICY_NEVER
        };
        if !req.option(WINHTTP_OPTION_REDIRECT_POLICY, policy)
            || !req.option(
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES,
            )
            || WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return Err(Failure::Network);
        }
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            null_mut(),
        ) == 0
            || status != 200
        {
            return Err(Failure::Network);
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            let mut count = 0;
            if started.elapsed() > Duration::from_secs(60)
                || WinHttpReadData(
                    req.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut count,
                ) == 0
            {
                return Err(Failure::Network);
            }
            if count == 0 {
                return Ok(bytes);
            }
            if bytes.len() + count as usize > limit {
                return Err(Failure::Invalid);
            }
            bytes.extend_from_slice(&chunk[..count as usize]);
        }
    }
}

pub fn check(previews: bool) -> Result<Option<Package>, Failure> {
    let feed = get(
        "api.github.com",
        &format!("/repos/{REPO}/releases?per_page=20"),
        2 * 1024 * 1024,
        false,
    )?;
    latest(&feed, version(CURRENT).ok_or(Failure::Invalid)?, previews)
}

fn sha256(bytes: &[u8]) -> Option<String> {
    let mut out = [0u8; 32];
    unsafe {
        let mut alg = null_mut();
        if BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, null(), 0) != 0 {
            return None;
        }
        let status = BCryptHash(
            alg,
            null(),
            0,
            bytes.as_ptr(),
            bytes.len() as u32,
            out.as_mut_ptr(),
            32,
        );
        BCryptCloseAlgorithmProvider(alg, 0);
        if status != 0 {
            return None;
        }
    }
    Some(out.iter().map(|b| format!("{b:02x}")).collect())
}

fn verified(pkg: &Package, bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    if bytes.len() != pkg.size || sha256(bytes).as_ref() != Some(&pkg.hash) {
        return Err(Failure::Invalid);
    }
    extract(bytes).ok_or(Failure::Invalid)
}

fn path_w(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn matches_version(path: &Path, [major, minor, patch]: Version) -> bool {
    let path = path_w(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 || size > MAX_BYTES as u32 {
            return false;
        }
        let mut buf = vec![0u8; size as usize];
        let mut value = null_mut();
        let mut len = 0;
        if GetFileVersionInfoW(path.as_ptr(), 0, size, buf.as_mut_ptr().cast()) == 0
            || VerQueryValueW(
                buf.as_ptr().cast(),
                windows_sys::w!("\\"),
                &mut value,
                &mut len,
            ) == 0
            || len < size_of::<VS_FIXEDFILEINFO>() as u32
            || value.is_null()
        {
            return false;
        }
        let info = value.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        info.dwFileVersionMS == (u32::from(major) << 16 | u32::from(minor))
            && info.dwFileVersionLS == u32::from(patch) << 16
    }
}

pub fn download(pkg: &Package) -> Result<Staged, Failure> {
    let target = version(&pkg.tag).ok_or(Failure::Invalid)?;
    if target <= version(CURRENT).ok_or(Failure::Invalid)? {
        return Err(Failure::Invalid);
    }
    let path = format!(
        "/{REPO}/releases/download/{}/{}",
        pkg.tag,
        filename(&pkg.tag)
    );
    let bytes = verified(pkg, &get("github.com", &path, pkg.size, true)?)?;
    let exe = std::env::current_exe().map_err(|_| Failure::Install)?;
    Staged::prepare(exe, bytes, target)
}

// Keep the validated bytes only until the UI thread decides whether it is
// safe to restart. No helper executable, script, or command-line file paths.
pub struct Staged {
    exe: PathBuf,
    temp: PathBuf,
    bytes: Vec<u8>,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.temp.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

// Unlike std::fs::rename, never replace an existing destination.
fn move_new(src: &Path, dst: &Path) -> io::Result<()> {
    if unsafe { MoveFileExW(path_w(src).as_ptr(), path_w(dst).as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Staged {
    fn prepare(exe: PathBuf, bytes: Vec<u8>, target: Version) -> Result<Self, Failure> {
        let temp = exe.with_extension(format!("{}.update", process::id()));
        plain(exe.parent().ok_or(Failure::Install)?, true).map_err(|_| Failure::Install)?;
        plain(&exe, false).map_err(|_| Failure::Install)?;
        let mut file = File::create_new(&temp).map_err(|_| Failure::Install)?;
        let staged = Self { exe, temp, bytes };
        let result = file.write_all(&staged.bytes).and_then(|_| file.sync_all());
        drop(file);
        result.map_err(|_| Failure::Install)?;
        let _guard = staged
            .lock_verified(&staged.temp)
            .map_err(|_| Failure::Install)?;
        if !matches_version(&staged.temp, target) {
            return Err(Failure::Invalid);
        }
        Ok(staged)
    }

    fn lock_verified(&self, path: &Path) -> io::Result<File> {
        plain(path, false)?;
        let mut f = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)?;
        if f.metadata()?.len() != self.bytes.len() as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut buf = [0; 16384];
        for part in self.bytes.chunks(buf.len()) {
            f.read_exact(&mut buf[..part.len()])?;
            if &buf[..part.len()] != part {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(f)
    }

    fn replace(mut self, start: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        let backup = self.exe.with_extension(format!("{CURRENT}.bak"));
        plain(&self.exe, false)?;
        move_new(&self.exe, &backup)?;
        if let Err(e) = move_new(&self.temp, &self.exe) {
            move_new(&backup, &self.exe)?;
            return Err(e);
        }
        // The staging name is now free. Reuse it on rollback so we never
        // need to overwrite an existing file to get the old image back.
        let vacant = std::mem::take(&mut self.temp);
        let started = self
            .lock_verified(&self.exe)
            .and_then(|_guard| start(&self.exe));
        if started.is_err() {
            move_new(&self.exe, &vacant)?;
            self.temp = vacant;
            move_new(&backup, &self.exe)?;
        }
        started
    }

    pub fn install(self, hidden: bool) -> Result<(), Failure> {
        self.replace(|exe| restart(exe, hidden))
            .map_err(|_| Failure::Install)
    }
}

fn event_name(pid: u32) -> Vec<u16> {
    wide(&format!("Local\\GatewaySwitch.Update.{pid}"))
}

// A child must reach Rust main before the old process releases the singleton.
// A missing loader/DLL or failed launch therefore triggers rollback.
fn restart(exe: &Path, hidden: bool) -> io::Result<()> {
    unsafe {
        let pid = process::id();
        let event = CreateEventW(null(), 1, 0, event_name(pid).as_ptr());
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(event);
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut cmd = Command::new(exe);
        cmd.arg("--updated").arg(pid.to_string());
        if hidden {
            cmd.arg("--minimized");
        }
        let result = cmd.spawn().and_then(|mut child| {
            let handles = [event, child.as_raw_handle()];
            if WaitForMultipleObjects(2, handles.as_ptr(), 0, 8000) == WAIT_OBJECT_0 {
                return Ok(());
            }
            let _ = child.kill();
            let _ = child.wait();
            Err(io::ErrorKind::TimedOut.into())
        });
        CloseHandle(event);
        result
    }
}

pub fn handoff(pid: u32) -> bool {
    unsafe {
        let parent = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if parent.is_null() {
            return false;
        }
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, event_name(pid).as_ptr());
        let ok = !event.is_null()
            && SetEvent(event) != 0
            && WaitForSingleObject(parent, 15000) == WAIT_OBJECT_0;
        if !event.is_null() {
            CloseHandle(event);
        }
        CloseHandle(parent);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "needs published GitHub release fixtures"]
    fn published_package() {
        let dir = PathBuf::from(std::env::var_os("GWS_FIXTURES").unwrap());
        let feed = fs::read(dir.join("feed.json")).unwrap();
        let pkg = latest(&feed, [4, 1, 0], true).unwrap().unwrap();
        let mut data = fs::read(dir.join("public.zip")).unwrap();
        let bytes = verified(&pkg, &data).unwrap();
        data[19] ^= 1;
        assert_eq!(verified(&pkg, &data), Err(Failure::Invalid));
        assert_eq!(bytes, fs::read(dir.join("gateway-switch.exe")).unwrap());
        let target = version(&pkg.tag).unwrap();
        let exe = dir.join(format!("experiment-{}.exe", process::id()));
        let backup = exe.with_extension(format!("{CURRENT}.bak"));
        fs::write(&exe, b"original").unwrap();
        let prepare = |v| Staged::prepare(exe.clone(), bytes.clone(), v);
        assert!(matches!(prepare([0, 0, 0]), Err(Failure::Invalid)));
        assert!(prepare(target)
            .unwrap()
            .replace(|_| Err(io::ErrorKind::PermissionDenied.into()))
            .is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        fs::write(&backup, b"existing backup").unwrap();
        assert!(prepare(target).unwrap().replace(|_| panic!()).is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"existing backup");
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        fs::remove_file(&backup).unwrap();
        let staged = prepare(target).unwrap();
        fs::write(&staged.temp, b"changed").unwrap();
        assert!(staged.replace(|_| panic!()).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        prepare(target)
            .unwrap()
            .replace(|path| {
                assert!(matches_version(path, target));
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        assert_eq!(fs::read(&exe).unwrap(), bytes);
        fs::remove_file(backup).unwrap();
        fs::remove_file(exe).unwrap();
    }
}
