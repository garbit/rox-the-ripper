//! MakeMKV's own settings file.
//!
//! `makemkvcon` has no command-line switch for track selection; it reads the
//! rule from the same settings file as the MakeMKV window. To apply a rule for
//! one rip, the value is set and then put back exactly as it was.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Key holding the track selection rule.
pub const SELECTION_KEY: &str = "app_DefaultSelectionString";

/// Where MakeMKV keeps its settings on this system, if it uses a file.
/// On Windows the settings live in the registry, which is not handled yet.
pub fn default_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(dirs::home_dir()?.join("Library/MakeMKV/settings.conf"))
    } else if cfg!(windows) {
        None
    } else {
        Some(dirs::home_dir()?.join(".MakeMKV/settings.conf"))
    }
}

/// Read one value. A missing file or key gives `None`.
pub fn get(path: &Path, key: &str) -> io::Result<Option<String>> {
    Ok(read(path)?.iter().find_map(|line| parse(line, key)))
}

/// Set one value, or remove the key when `value` is `None`. Every other line
/// in the file is preserved.
pub fn set(path: &Path, key: &str, value: Option<&str>) -> io::Result<()> {
    let mut lines: Vec<String> = read(path)?
        .into_iter()
        .filter(|line| parse(line, key).is_none())
        .collect();
    if let Some(value) = value {
        lines.push(format!("{key} = \"{}\"", escape(value)));
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("conf.rox-tmp");
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

fn read(path: &Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// The value of `key` if `line` is `key = "value"`.
fn parse(line: &str, key: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(key)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape(inner))
}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// A selection rule put in place for the duration of one rip. Dropping it
/// restores whatever was there before, including "nothing".
pub struct SelectionOverride {
    path: PathBuf,
    /// The rule that was there before, if any.
    previous: Option<String>,
    /// Whether the settings file existed before the override.
    file_existed: bool,
}

impl SelectionOverride {
    pub fn apply(path: &Path, rule: &str) -> io::Result<Self> {
        let file_existed = path.exists();
        let previous = get(path, SELECTION_KEY)?;
        set(path, SELECTION_KEY, Some(rule))?;
        Ok(Self {
            path: path.to_owned(),
            previous,
            file_existed,
        })
    }
}

impl Drop for SelectionOverride {
    fn drop(&mut self) {
        // Nothing useful can be done with a failure here; the next rip sets
        // the rule again anyway.
        if self.file_existed {
            let _ = set(&self.path, SELECTION_KEY, self.previous.as_deref());
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const RULE: &str = "-sel:all,+sel:video,+sel:(audio&(eng|nolang)),=100:all";

    #[test]
    fn missing_file_reads_as_nothing_and_is_created_on_write() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("MakeMKV/settings.conf");
        assert_eq!(get(&path, SELECTION_KEY).unwrap(), None);

        set(&path, SELECTION_KEY, Some(RULE)).unwrap();

        assert_eq!(get(&path, SELECTION_KEY).unwrap().as_deref(), Some(RULE));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{SELECTION_KEY} = \"{RULE}\"\n")
        );
    }

    #[test]
    fn other_lines_are_preserved() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        let original = "#\n# MakeMKV settings file\n#\n\napp_Key = \"T-secret\"\napp_DefaultSelectionString = \"+sel:all\"\napp_PreferredLanguage = \"eng\"\n";
        fs::write(&path, original).unwrap();

        set(&path, SELECTION_KEY, Some(RULE)).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("app_Key = \"T-secret\""));
        assert!(text.contains("app_PreferredLanguage = \"eng\""));
        assert!(text.contains("# MakeMKV settings file"));
        assert!(!text.contains("+sel:all\""));
        assert_eq!(text.matches(SELECTION_KEY).count(), 1);

        set(&path, SELECTION_KEY, None).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(SELECTION_KEY));
        assert!(text.contains("app_Key = \"T-secret\""));
    }

    #[test]
    fn a_similar_key_is_not_mistaken_for_ours() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        fs::write(&path, "app_DefaultSelectionStringBackup = \"keep me\"\n").unwrap();
        assert_eq!(get(&path, SELECTION_KEY).unwrap(), None);
        set(&path, SELECTION_KEY, Some(RULE)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("keep me"));
    }

    #[test]
    fn quotes_and_backslashes_survive() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        let awkward = r#"C:\Videos\"new""#;
        set(&path, "app_DestinationDir", Some(awkward)).unwrap();
        assert_eq!(
            get(&path, "app_DestinationDir").unwrap().as_deref(),
            Some(awkward)
        );
    }

    #[test]
    fn override_restores_the_previous_rule() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        fs::write(&path, "app_DefaultSelectionString = \"+sel:all\"\n").unwrap();
        {
            let _guard = SelectionOverride::apply(&path, RULE).unwrap();
            assert_eq!(get(&path, SELECTION_KEY).unwrap().as_deref(), Some(RULE));
        }
        assert_eq!(
            get(&path, SELECTION_KEY).unwrap().as_deref(),
            Some("+sel:all")
        );
    }

    #[test]
    fn override_removes_the_key_if_there_was_none() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        fs::write(&path, "app_Key = \"T-secret\"\n").unwrap();
        {
            let _guard = SelectionOverride::apply(&path, RULE).unwrap();
        }
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "app_Key = \"T-secret\"\n"
        );
    }

    #[test]
    fn override_leaves_no_file_behind_if_there_was_none() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        {
            let _guard = SelectionOverride::apply(&path, RULE).unwrap();
            assert!(path.exists());
        }
        assert!(!path.exists());
    }
}
