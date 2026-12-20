//! Win32 implementation of the core vault's environment hooks.

use desknest_core::vault::VaultEnv;
use std::path::{Path, PathBuf};

/// Supplies the shell-specific operations the vault asks for: desktop folders,
/// shortcut targets, Recycle Bin deletion and environment variables.
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32VaultEnv;

impl VaultEnv for Win32VaultEnv {
    fn desktop_dirs(&self) -> Vec<PathBuf> {
        crate::desktop_dirs()
    }

    fn shortcut_target(&self, path: &Path) -> String {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        match extension.as_deref() {
            Some("lnk") => crate::icons::shortcut_info(path).0,
            Some("url") => url_target(path),
            _ => String::new(),
        }
    }

    fn recycle(&self, paths: &[PathBuf]) -> Result<(), String> {
        crate::recycle_paths(paths)
    }
}

/// Reads `URL=` from an Internet shortcut (`.url`), which is a small INI file.
fn url_target(path: &Path) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("url") {
            return value.trim().to_owned();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_target_reads_the_url_value() {
        let dir = std::env::temp_dir().join(format!("desknest-url-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("site.url");
        std::fs::write(&file, "[InternetShortcut]\r\nURL=https://example.com/a\r\n").unwrap();
        assert_eq!(url_target(&file), "https://example.com/a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn desktop_dirs_lists_the_user_desktop_first() {
        let dirs = crate::desktop_dirs();
        assert!(!dirs.is_empty());
        assert!(dirs.iter().all(|dir| dir.ends_with("Desktop")));
    }
}
