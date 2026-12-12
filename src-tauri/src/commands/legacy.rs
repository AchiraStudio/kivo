//! Kivo used to ship a PowerShell script that installed a "Kivo + AGY" launcher. The AI window
//! replaces it, so every start clears what that script left behind. Only files that are provably
//! the script's own are touched.

use std::path::Path;
use tauri::{AppHandle, Manager};

const SHORTCUT: &str = "Kivo + AGY.lnk";

/// A shortcut file stores its target and arguments, so it names the script it runs.
fn runs_the_script(shortcut: &[u8]) -> bool {
    let ascii = b"kivo-aio".to_vec();
    let wide: Vec<u8> = "kivo-aio".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    [ascii, wide]
        .iter()
        .any(|needle| shortcut.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle)))
}

fn remove_shortcut(dir: &Path) -> bool {
    let path = dir.join(SHORTCUT);
    match std::fs::read(&path) {
        Ok(bytes) if runs_the_script(&bytes) => std::fs::remove_file(&path).is_ok(),
        _ => false,
    }
}

/// The script kept a copy of itself, a config file and logs here, nothing else.
fn remove_script_folder(dir: &Path) -> bool {
    let only_its_own = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .all(|e| matches!(e.file_name().to_string_lossy().as_ref(), "kivo-aio.ps1" | "config.json" | "logs"))
        })
        .unwrap_or(false);
    only_its_own && std::fs::remove_dir_all(dir).is_ok()
}

/// Returns what was removed.
pub fn remove_old_setup(app: &AppHandle) -> Vec<String> {
    let mut removed = Vec::new();
    if !cfg!(windows) {
        return removed;
    }
    // Phones have no desktop folder; the script only ever existed on Windows PCs.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Ok(desktop) = app.path().desktop_dir() {
        if remove_shortcut(&desktop) {
            removed.push("pintasan Desktop".to_string());
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let programs = Path::new(&appdata).join("Microsoft").join("Windows").join("Start Menu").join("Programs");
        if remove_shortcut(&programs) {
            removed.push("pintasan Start Menu".to_string());
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if remove_script_folder(&Path::new(&local).join("KivoAIO")) {
            removed.push("folder KivoAIO".to_string());
            // The script could also have registered agy's Remote Control as a background daemon.
            if let Some(agy) = super::agent::find_binary(app, "agy") {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new(agy)
                        .args(["remote-control", "stop"])
                        .creation_flags(0x0800_0000)
                        .output();
                }
                #[cfg(not(windows))]
                let _ = agy;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kivo-legacy-{}-{}", name, uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_the_scripts_own_shortcut_is_removed() {
        let dir = temp("lnk");
        let wide: Vec<u8> = "-File C:\\x\\kivo-aio.ps1 -Launch".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        std::fs::write(dir.join(SHORTCUT), wide).unwrap();
        assert!(remove_shortcut(&dir));
        assert!(!dir.join(SHORTCUT).exists());

        std::fs::write(dir.join(SHORTCUT), b"a shortcut the user made with this name").unwrap();
        assert!(!remove_shortcut(&dir));
        assert!(dir.join(SHORTCUT).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_with_anything_else_in_it_is_left_alone() {
        let ours = temp("ours");
        std::fs::write(ours.join("kivo-aio.ps1"), "x").unwrap();
        std::fs::create_dir(ours.join("logs")).unwrap();
        assert!(remove_script_folder(&ours));
        assert!(!ours.exists());

        let mixed = temp("mixed");
        std::fs::write(mixed.join("kivo-aio.ps1"), "x").unwrap();
        std::fs::write(mixed.join("my-notes.txt"), "keep").unwrap();
        assert!(!remove_script_folder(&mixed));
        assert!(mixed.join("my-notes.txt").exists());
        let _ = std::fs::remove_dir_all(mixed);
    }
}
