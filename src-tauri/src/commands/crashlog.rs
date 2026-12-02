//! A crash log the person using the app can actually read.
//!
//! When the app dies on a phone there is no console and the app's private folder cannot be opened,
//! so "it just crashes" came with no way to learn why. Every Rust panic is now written here with
//! where it happened, and the app shows the log the next time it opens so it can be copied and
//! sent over without adb.
//!
//! This only sees Rust panics. A native crash, an out-of-memory kill or an ANR never reaches it.

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// The file is trimmed to this size so a crash loop cannot fill the phone's storage.
const MAX_LOG_BYTES: usize = 48 * 1024;
/// How much of the log is handed to the UI.
const MAX_SHOWN_BYTES: usize = 6 * 1024;

pub fn log_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join("crash.log"))
}

/// The last `max_bytes` of `text`, never cutting a multi-byte character in half.
pub fn trim_tail(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Appends `entry` to the log, creating it if needed and keeping only the newest part.
pub fn append_entry(path: &Path, entry: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let combined = format!("{existing}{entry}\n");
    let _ = std::fs::write(path, trim_tail(&combined, MAX_LOG_BYTES));
}

/// Records every panic in `path`, then lets the previous hook (the normal stderr report) run.
pub fn install_panic_hook(path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown location".to_string());
        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "(no message)".to_string()
        };
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        append_entry(
            &path,
            &format!(
                "[{}] PANIC in thread '{}' at {}\n{}\n",
                chrono::Local::now().to_rfc3339(),
                thread,
                place,
                message
            ),
        );
        previous(info);
    }));
}

/// The newest part of the crash log, or nothing if the app has not crashed.
#[tauri::command]
pub fn get_crash_log(app: AppHandle) -> Result<Option<String>, String> {
    let Some(path) = log_path(&app) else {
        return Ok(None);
    };
    Ok(match std::fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => Some(trim_tail(&text, MAX_SHOWN_BYTES).to_string()),
        _ => None,
    })
}

#[tauri::command]
pub fn clear_crash_log(app: AppHandle) -> Result<(), String> {
    if let Some(path) = log_path(&app) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kivo-crashlog-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("crash.log")
    }

    #[test]
    fn short_text_is_kept_whole() {
        assert_eq!(trim_tail("abc", 10), "abc");
    }

    #[test]
    fn long_text_keeps_the_newest_part() {
        assert_eq!(trim_tail("0123456789", 4), "6789");
    }

    #[test]
    fn trimming_never_splits_a_multibyte_character() {
        // "é" is two bytes; cutting between them would make invalid UTF-8 and panic on slicing.
        let text = "ééééé"; // 10 bytes
        let tail = trim_tail(text, 5);
        assert!(tail.chars().all(|c| c == 'é'));
        assert!(tail.len() <= 5);
    }

    #[test]
    fn entries_accumulate_and_the_file_is_created_with_its_folder() {
        let path = temp_log("append");
        append_entry(&path, "first");
        append_entry(&path, "second");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("first") && text.contains("second"));
        assert!(text.find("first") < text.find("second"), "oldest first");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_log_is_bounded_so_a_crash_loop_cannot_fill_storage() {
        let path = temp_log("bounded");
        let big = "x".repeat(40 * 1024);
        for _ in 0..5 {
            append_entry(&path, &big);
        }
        append_entry(&path, "NEWEST");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() <= MAX_LOG_BYTES);
        assert!(text.contains("NEWEST"), "the newest entry must survive trimming");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
