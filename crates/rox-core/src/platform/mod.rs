//! The only operating-system-specific code: finding MakeMKV and opening the tray.

use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum EjectError {
    #[error("ejecting the tray is not implemented on this operating system yet")]
    Unsupported,
    #[error("could not run {tool}: {source}")]
    Spawn {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("the drive refused to eject: {0}")]
    Refused(String),
}

/// File names `makemkvcon` goes by on this system.
fn makemkvcon_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["makemkvcon64.exe", "makemkvcon.exe"]
    } else {
        &["makemkvcon"]
    }
}

/// Standard install locations for `makemkvcon` on this system.
pub fn makemkvcon_install_locations() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        paths.push("/Applications/MakeMKV.app/Contents/MacOS/makemkvcon".into());
        if let Some(home) = std::env::var_os("HOME") {
            paths.push(
                PathBuf::from(home).join("Applications/MakeMKV.app/Contents/MacOS/makemkvcon"),
            );
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var) {
                for name in makemkvcon_names() {
                    paths.push(PathBuf::from(&base).join("MakeMKV").join(name));
                }
            }
        }
    } else {
        paths.push("/usr/bin/makemkvcon".into());
        paths.push("/usr/local/bin/makemkvcon".into());
    }
    paths
}

/// Locate `makemkvcon`: the explicit path if given, else the standard install
/// locations, else the `PATH`.
pub fn find_makemkvcon(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_owned());
    }
    makemkvcon_install_locations()
        .into_iter()
        .chain(search_path(makemkvcon_names()))
        .find(|p| p.is_file())
}

fn search_path(names: &[&str]) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .collect()
}

/// Open the drive tray, ejecting any disc.
///
/// `device` is the operating-system device of the drive when known (as
/// reported by MakeMKV); it is used to target the right drive or as a fallback.
pub async fn eject(device: Option<&str>) -> Result<(), EjectError> {
    eject_impl(device).await
}

#[cfg(target_os = "macos")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    let first = run("drutil", &["tray", "eject"]).await;
    let Some(device) = device else {
        return first;
    };
    match first {
        Ok(()) => Ok(()),
        // MakeMKV reports the raw node (/dev/rdiskN); diskutil wants /dev/diskN.
        Err(_) => {
            run(
                "diskutil",
                &["eject", &device.replace("/dev/rdisk", "/dev/disk")],
            )
            .await
        }
    }
}

#[cfg(target_os = "linux")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    match device {
        Some(device) => run("eject", &[device]).await,
        None => run("eject", &[]).await,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn eject_impl(_device: Option<&str>) -> Result<(), EjectError> {
    Err(EjectError::Unsupported)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn run(tool: &'static str, args: &[&str]) -> Result<(), EjectError> {
    let output = Command::new(tool)
        .args(args)
        .output()
        .await
        .map_err(|source| EjectError::Spawn { tool, source })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("no details given")
        .to_owned();
    Err(EjectError::Refused(format!("{tool}: {detail}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_path_must_exist() {
        assert_eq!(
            find_makemkvcon(Some(Path::new("/nonexistent/makemkvcon"))),
            None
        );
        let me = std::env::current_exe().unwrap();
        assert_eq!(find_makemkvcon(Some(&me)), Some(me));
    }

    #[test]
    fn install_locations_are_listed_for_this_system() {
        assert!(!makemkvcon_install_locations().is_empty());
    }
}
