//! Download and install MakeMKV from its official site.
//!
//! The installer is fetched from makemkv.com and checked against the SHA-256
//! hash MakeMKV publishes beside it before anything is installed. On macOS the
//! app is copied out of the disk image into an Applications folder. Windows
//! and Linux get the download page instead: Windows needs its own installer to
//! run with administrator rights, and Linux builds MakeMKV from source.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

const SITE: &str = "https://www.makemkv.com";
const DOWNLOAD_PAGE: &str = "https://www.makemkv.com/download/";

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("could not reach makemkv.com: {0}")]
    Network(String),
    #[error("makemkv.com's download page has changed, so the installer could not be found")]
    PageChanged,
    #[error("the download did not match the checksum MakeMKV publishes, so it was not installed")]
    ChecksumMismatch,
    #[error("installing automatically is only available on macOS")]
    Unsupported,
    #[error("MakeMKV is running; quit it and try again")]
    InUse,
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The current release, as listed on the download page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    pub version: String,
    pub file_name: String,
    pub url: String,
    pub sha256: String,
}

/// What happened, step by step, so a person can watch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "step")]
pub enum InstallStep {
    FindingRelease,
    Downloading { done: u64, total: Option<u64> },
    Checking,
    Installing,
    Done { path: PathBuf, version: String },
}

fn client() -> Result<reqwest::Client, InstallError> {
    reqwest::Client::builder()
        .user_agent(concat!("rox-the-ripper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| InstallError::Network(e.to_string()))
}

async fn get_text(client: &reqwest::Client, url: &str) -> Result<String, InstallError> {
    client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| InstallError::Network(e.without_url().to_string()))?
        .text()
        .await
        .map_err(|e| InstallError::Network(e.without_url().to_string()))
}

/// The installer file name for this system, given the download page.
fn installer_name(page: &str) -> Option<String> {
    let (prefix, suffix) = if cfg!(windows) {
        ("Setup_MakeMKV_v", ".exe")
    } else {
        ("makemkv_v", "_osx.dmg")
    };
    link_ending(page, prefix, suffix)
}

/// The first `/download/<prefix>…<suffix>` link on the page, as a file name.
fn link_ending(page: &str, prefix: &str, suffix: &str) -> Option<String> {
    let start = format!("/download/{prefix}");
    page.match_indices(&start).find_map(|(at, _)| {
        let rest = &page[at + "/download/".len()..];
        let end = rest.find(['\'', '"', ' ', '>'])?;
        let name = &rest[..end];
        (name.ends_with(suffix) && name.len() <= 80).then(|| name.to_owned())
    })
}

/// Version number in an installer name: `makemkv_v2.0.0_osx.dmg` → `2.0.0`.
fn version_of(file_name: &str) -> Option<String> {
    let after = &file_name[file_name.find("_v")? + 2..];
    let version: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let version = version.trim_end_matches('.').to_owned();
    (!version.is_empty()).then_some(version)
}

/// The hash for `file_name` in MakeMKV's hash file (`<hex>  <name>` lines).
fn hash_for(hashes: &str, file_name: &str) -> Option<String> {
    hashes.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        (name == file_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_lowercase())
    })
}

/// Look up the current release for this system on makemkv.com.
pub async fn latest_release() -> Result<Release, InstallError> {
    let client = client()?;
    let page = get_text(&client, DOWNLOAD_PAGE).await?;
    let file_name = installer_name(&page)
        // Read from a web page and joined to a folder path: a plain name only.
        .filter(|name| {
            !name.starts_with('.')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .ok_or(InstallError::PageChanged)?;
    let version = version_of(&file_name).ok_or(InstallError::PageChanged)?;
    let hash_file = link_ending(&page, "makemkv-sha-", ".txt").ok_or(InstallError::PageChanged)?;
    let hashes = get_text(&client, &format!("{SITE}/download/{hash_file}")).await?;
    let sha256 = hash_for(&hashes, &file_name).ok_or(InstallError::PageChanged)?;
    Ok(Release {
        url: format!("{SITE}/download/{file_name}"),
        version,
        file_name,
        sha256,
    })
}

/// Download `release` into `dir`, reporting bytes as they arrive, and check
/// it against the published hash. A file that does not match is deleted.
pub async fn download(
    release: &Release,
    dir: &Path,
    on_step: &mut (dyn FnMut(InstallStep) + Send),
) -> Result<PathBuf, InstallError> {
    use tokio::io::AsyncWriteExt;

    let client = client()?;
    let mut response = client
        .get(&release.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| InstallError::Network(e.without_url().to_string()))?;
    let total = response.content_length();
    tokio::fs::create_dir_all(dir).await?;
    let path = dir.join(&release.file_name);
    let mut file = tokio::fs::File::create(&path).await?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    on_step(InstallStep::Downloading { done, total });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| InstallError::Network(e.without_url().to_string()))?
    {
        file.write_all(&chunk).await?;
        hasher.update(&chunk);
        done += chunk.len() as u64;
        on_step(InstallStep::Downloading { done, total });
    }
    file.flush().await?;
    drop(file);

    on_step(InstallStep::Checking);
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != release.sha256 {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(InstallError::ChecksumMismatch);
    }
    Ok(path)
}

/// The Applications folder to install into: the system one if it can be
/// written to, otherwise the user's own.
pub fn applications_dir() -> PathBuf {
    let system = PathBuf::from("/Applications");
    let writable = tempfile_in(&system).is_ok();
    if writable {
        system
    } else {
        dirs::home_dir()
            .map(|home| home.join("Applications"))
            .unwrap_or(system)
    }
}

fn tempfile_in(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".rox-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(probe)
}

/// Download the current MakeMKV, check it, and install it into
/// `applications`. An older copy there is moved to the Trash first.
/// Returns where `makemkvcon` now is.
///
/// Opening the disk image accepts MakeMKV's licence agreement on the user's
/// behalf, as clicking "Agree" would; callers must say so before starting.
pub async fn install(
    applications: &Path,
    work_dir: &Path,
    on_step: &mut (dyn FnMut(InstallStep) + Send),
) -> Result<PathBuf, InstallError> {
    if !cfg!(target_os = "macos") {
        return Err(InstallError::Unsupported);
    }
    on_step(InstallStep::FindingRelease);
    let release = latest_release().await?;
    let image = download(&release, work_dir, on_step).await?;
    on_step(InstallStep::Installing);
    let applications = applications.to_owned();
    let work_dir = work_dir.to_owned();
    let installed = tokio::task::spawn_blocking(move || {
        let result = copy_app_from_image(&image, &applications, &work_dir);
        let _ = std::fs::remove_file(&image);
        result
    })
    .await
    .map_err(|e| InstallError::Failed(e.to_string()))??;
    let makemkvcon = installed.join("Contents/MacOS/makemkvcon");
    on_step(InstallStep::Done {
        path: makemkvcon.clone(),
        version: release.version,
    });
    Ok(makemkvcon)
}

fn copy_app_from_image(
    image: &Path,
    applications: &Path,
    work_dir: &Path,
) -> Result<PathBuf, InstallError> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mount = work_dir.join("mount");
    std::fs::create_dir_all(&mount)?;
    let mut attach = Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(image)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    // The image shows a licence agreement; "Y" accepts it.
    if let Some(mut stdin) = attach.stdin.take() {
        let _ = stdin.write_all(b"Y\n");
    }
    let attached = attach.wait_with_output()?;
    if !attached.status.success() {
        return Err(InstallError::Failed(format!(
            "the disk image would not open: {}",
            String::from_utf8_lossy(&attached.stderr).trim()
        )));
    }

    let result = (|| -> Result<PathBuf, InstallError> {
        let source = mount.join("MakeMKV.app");
        if !source.is_dir() {
            return Err(InstallError::Failed(
                "the disk image does not contain MakeMKV.app".to_owned(),
            ));
        }
        std::fs::create_dir_all(applications)?;
        let target = applications.join("MakeMKV.app");
        // Copy beside the target first, so a failure leaves any old copy whole.
        let partial = applications.join(".MakeMKV.app.rox-partial");
        if partial.exists() {
            std::fs::remove_dir_all(&partial)?;
        }
        let copied = Command::new("ditto").arg(&source).arg(&partial).status()?;
        if !copied.success() {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(InstallError::Failed("copying MakeMKV failed".to_owned()));
        }
        if target.exists() {
            if makemkv_running() {
                let _ = std::fs::remove_dir_all(&partial);
                return Err(InstallError::InUse);
            }
            move_to_trash(&target)?;
        }
        std::fs::rename(&partial, &target)?;
        Ok(target)
    })();

    let _ = Command::new("hdiutil")
        .args(["detach", "-quiet"])
        .arg(&mount)
        .status();
    let _ = std::fs::remove_dir(&mount);
    result
}

fn makemkv_running() -> bool {
    std::process::Command::new("pgrep")
        .args(["-x", "makemkvcon"])
        .output()
        .is_ok_and(|out| out.status.success())
        || std::process::Command::new("pgrep")
            .args(["-f", "MakeMKV.app/Contents/MacOS/MakeMKV"])
            .output()
            .is_ok_and(|out| out.status.success())
}

/// Move an old copy to the user's Trash rather than deleting it.
fn move_to_trash(path: &Path) -> Result<(), InstallError> {
    let trash = dirs::home_dir()
        .map(|home| home.join(".Trash"))
        .filter(|t| t.is_dir())
        .ok_or_else(|| InstallError::Failed("the Trash could not be found".to_owned()))?;
    let name = path.file_name().map_or_else(
        || "MakeMKV.app".into(),
        |n| n.to_string_lossy().into_owned(),
    );
    let mut destination = trash.join(&name);
    let mut n = 1;
    while destination.exists() {
        n += 1;
        destination = trash.join(format!("{} {n}.app", name.trim_end_matches(".app")));
    }
    std::fs::rename(path, &destination).map_err(|e| {
        InstallError::Failed(format!(
            "the old MakeMKV could not be moved to the Trash: {e}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines as they appear on the real page (16 Nov 2026).
    const PAGE: &str = "<li><a href='/download/Setup_MakeMKV_v2.0.0.exe'>MakeMKV 2.0.0 for Windows</a></li>\n\
        <li><a href='/download/makemkv_v2.0.0_osx.dmg'>MakeMKV 2.0.0 for Mac OS X</a></li>\n\
        <li>Files integrity may be checked using <a href='/download/makemkv-sha-2.0.0.txt'>hash file</a></li>";

    const HASHES: &str = "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n\
        f4e609bd34042a95b82a37d036d099a96e4480ff43d2bbb0bee009757bd74b72  Setup_MakeMKV_v2.0.0.exe\n\
        e3adad095fb9344e23870d99fd9770a187816332c5a2aa1b226c0bd4a922867a  makemkv_v2.0.0_osx.dmg\n\
        -----BEGIN PGP SIGNATURE-----\n";

    #[test]
    fn finds_installers_and_hash_file() {
        assert_eq!(
            link_ending(PAGE, "makemkv_v", "_osx.dmg").as_deref(),
            Some("makemkv_v2.0.0_osx.dmg")
        );
        assert_eq!(
            link_ending(PAGE, "Setup_MakeMKV_v", ".exe").as_deref(),
            Some("Setup_MakeMKV_v2.0.0.exe")
        );
        assert_eq!(
            link_ending(PAGE, "makemkv-sha-", ".txt").as_deref(),
            Some("makemkv-sha-2.0.0.txt")
        );
        assert_eq!(link_ending(PAGE, "nothing_", ".zip"), None);
        assert!(installer_name(PAGE).is_some());
    }

    #[test]
    fn versions_and_hashes() {
        assert_eq!(
            version_of("makemkv_v2.0.0_osx.dmg").as_deref(),
            Some("2.0.0")
        );
        assert_eq!(
            version_of("Setup_MakeMKV_v1.18.4.exe").as_deref(),
            Some("1.18.4")
        );
        assert_eq!(version_of("nothing.dmg"), None);
        assert_eq!(
            hash_for(HASHES, "makemkv_v2.0.0_osx.dmg").as_deref(),
            Some("e3adad095fb9344e23870d99fd9770a187816332c5a2aa1b226c0bd4a922867a")
        );
        assert_eq!(hash_for(HASHES, "makemkv_v9.dmg"), None);
        assert_eq!(
            hash_for("short  makemkv_v2.0.0_osx.dmg", "makemkv_v2.0.0_osx.dmg"),
            None
        );
    }
}
