// The release feed is the trust boundary. Never use a server-supplied path as a
// local filename, or accept a size/digest from the downloaded ZIP.
use serde::Deserialize;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub type Version = [u16; 3];

pub fn version(tag: &str) -> Option<Version> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut v = [0; 3];
    for n in &mut v {
        let part = parts.next()?;
        *n = part.parse().ok()?;
        if n.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(v)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub tag: String,
    pub size: usize,
    pub hash: String,
    pub preview: bool,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: usize,
    digest: Option<String>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Failure {
    #[cfg(windows)]
    Network,
    Invalid,
    #[cfg(windows)]
    Install,
}

pub fn latest(data: &[u8], current: Version, previews: bool) -> Result<Option<Package>, Failure> {
    let releases: Vec<Release> = serde_json::from_slice(data).map_err(|_| Failure::Invalid)?;
    let Some((_, release)) = releases
        .into_iter()
        .filter(|r| !r.draft && (previews || !r.prerelease))
        .filter_map(|r| Some((version(&r.tag_name)?, r)))
        .filter(|(v, _)| *v > current)
        .max_by_key(|(v, _)| *v)
    else {
        return Ok(None);
    };
    let tag = release.tag_name;
    let name = filename(&tag);
    let mut assets = release.assets.into_iter().filter(|a| a.name == name);
    let asset = assets.next().ok_or(Failure::Invalid)?;
    if assets.next().is_some()
        || asset.state != "uploaded"
        || !(1..=MAX_BYTES).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    let hash = asset
        .digest
        .as_deref()
        .and_then(|h| h.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or(Failure::Invalid)?
        .to_ascii_lowercase();
    Ok(Some(Package {
        tag,
        size: asset.size,
        hash,
        preview: release.prerelease,
    }))
}

fn filename(tag: &str) -> String {
    format!("GatewaySwitch-{}-windows-x64.zip", &tag[1..])
}

// Read exactly one root executable. Other entries never reach the filesystem.
fn extract(bytes: &[u8]) -> Option<Vec<u8>> {
    use rawzip::{CompressionMethod, ZipArchive};
    let archive = ZipArchive::from_slice(bytes).ok()?;
    let mut entries = archive.entries();
    let mut result = None;
    for _ in 0..128 {
        let Some(e) = entries.next_entry().ok()? else {
            return result;
        };
        if e.file_path().as_bytes() != b"gateway-switch.exe" {
            continue;
        }
        let size = usize::try_from(e.uncompressed_size_hint()).ok()?;
        if result.is_some() || !(128..=MAX_BYTES).contains(&size) {
            return None;
        }
        let file = archive.get_entry(e.wayfinder()).ok()?;
        let data = file.data();
        let exe = match e.compression_method() {
            CompressionMethod::Store if size == data.len() => data.to_vec(),
            CompressionMethod::Deflate => {
                miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()?
            }
            _ => return None,
        };
        if exe.len() != size || !exe.starts_with(b"MZ") {
            return None;
        }
        let offset = u32::from_le_bytes(exe.get(60..64)?.try_into().ok()?) as usize;
        if !exe.get(offset..)?.starts_with(b"PE\0\0\x64\x86") {
            return None;
        }
        std::io::copy(&mut file.verifying_reader(&exe[..]), &mut std::io::sink()).ok()?;
        result = Some(exe);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn release(tag: &str, preview: bool) -> serde_json::Value {
        json!({"tag_name":tag, "prerelease":preview, "draft":false, "assets":[
            {"name":filename(tag),"state":"uploaded","size":1000,"digest":format!("sha256:{}", "a".repeat(64))}]})
    }
    #[test]
    fn numeric_versions_and_channels() {
        for bad in [
            "x1.2.3",
            "v01.0.0",
            "v1.2",
            "v1.2.3.4",
            "v1.2.65536",
            "v1.2.3/..",
            "v+1.0.0",
            "v4.5.0-beta",
        ] {
            assert_eq!(version(bad), None);
        }
        let mut draft = release("v9.9.9", false);
        draft["draft"] = json!(true);
        let data = json!([
            draft,
            release("v4.10.0", true),
            release("v4.9.1", false),
            release("v4.3.0", false)
        ])
        .to_string();
        let check = |v, p| latest(data.as_bytes(), v, p).unwrap().map(|a| a.tag);
        assert_eq!(check([4, 3, 0], true).as_deref(), Some("v4.10.0"));
        assert_eq!(check([4, 3, 0], false).as_deref(), Some("v4.9.1"));
        assert_eq!(check([4, 9, 1], false), None);
        assert_eq!(check([5, 0, 0], true), None);
    }
    #[test]
    fn reject_unverified_or_oversized_assets() {
        for (field, value) in [
            ("digest", json!(null)),
            ("digest", json!("sha256:xx")),
            ("size", json!(MAX_BYTES + 1)),
            ("state", json!("new")),
            ("name", json!("other.exe")),
        ] {
            let mut r = release("v5.1.0", false);
            r["assets"][0][field] = value;
            assert_eq!(
                latest(json!([r]).to_string().as_bytes(), [5, 0, 0], true),
                Err(Failure::Invalid)
            );
        }
        assert_eq!(extract(b"not a zip"), None);
    }

    #[test]
    fn extract_only_root_x64_executable() {
        use std::io::Write;
        fn zip(name: &str, machine: u8) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut archive = rawzip::ZipArchiveWriter::new(&mut bytes);
            let mut exe = [0u8; 256];
            exe[..2].copy_from_slice(b"MZ");
            exe[60] = 100;
            exe[100..106].copy_from_slice(&[80, 69, 0, 0, machine, 0x86]);
            let (mut file, cfg) = archive.new_file(name).start().unwrap();
            let mut w = cfg.wrap(&mut file);
            w.write_all(&exe).unwrap();
            let (_, descriptor) = w.finish().unwrap();
            file.finish(descriptor).unwrap();
            archive.finish().unwrap();
            bytes
        }
        assert!(extract(&zip("gateway-switch.exe", 0x64)).is_some());
        assert!(extract(&zip("gateway-switch.exe", 0x14)).is_none());
        assert!(extract(&zip("dir/gateway-switch.exe", 0x64)).is_none());
    }
}
