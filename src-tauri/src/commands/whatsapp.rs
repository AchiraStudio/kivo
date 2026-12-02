//! Opens a WhatsApp chat the way the user chose on THIS device.
//!
//! Why this exists: `wa.me` links cannot pick a sender. Whichever WhatsApp account is signed in
//! to the app or browser that handles the link is the one that sends. So "choose between two
//! numbers" can only mean "choose which app / signed-in profile opens the chat":
//!
//! * `app`     - the WhatsApp Desktop app, through the `whatsapp:` protocol.
//! * `web`     - WhatsApp Web inside a chosen Chrome / Edge / Brave profile. Each profile keeps
//!               its own WhatsApp login, so two profiles give two numbers.
//! * `default` - a `wa.me` link in the system default browser.
//!
//! URLs are launched with ShellExecute (the `open` crate), never through `cmd /C start`, because
//! `cmd` treats the `&` in `?phone=..&text=..` as a command separator and truncates the link.
//!
//! The frontend never sends an executable path: browsers and profiles are looked up here and the
//! request may only name one that was discovered.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Windows rejects URLs over ~2083 characters in ShellExecute.
const MAX_URL_LEN: usize = 2000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenWhatsAppRequest {
    /// Digits only, country code included (the frontend normalizes 08xx to 628xx).
    pub phone: String,
    #[serde(default)]
    pub text: String,
    /// "default" | "app" | "web"
    pub method: String,
    /// Browser id from `get_whatsapp_capabilities` ("chrome" | "edge" | "brave"). Method "web" only.
    #[serde(default)]
    pub browser: String,
    /// Profile directory name such as "Default" or "Profile 2". Method "web" only.
    #[serde(default)]
    pub profile: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BrowserProfile {
    pub dir: String,
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WhatsAppBrowser {
    pub id: String,
    pub name: String,
    pub profiles: Vec<BrowserProfile>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppCapabilities {
    /// False only when we can positively tell WhatsApp Desktop is not registered.
    pub desktop_app_installed: bool,
    pub browsers: Vec<WhatsAppBrowser>,
}

#[allow(dead_code)] // `exe` is only read on Windows
struct InstalledBrowser {
    id: &'static str,
    name: &'static str,
    exe: PathBuf,
    data_dir: PathBuf,
}

// ---------------------------------------------------------------------------------------------
// Pure helpers (unit tested)
// ---------------------------------------------------------------------------------------------

fn valid_phone(phone: &str) -> bool {
    (8..=15).contains(&phone.len()) && phone.bytes().all(|b| b.is_ascii_digit())
}

/// RFC 3986 percent-encoding: everything except unreserved characters is escaped, so newlines,
/// `&`, `#`, spaces and emoji all survive the trip through a URL.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn build_url(method: &str, phone: &str, text: &str) -> String {
    let text_part = |sep: char| {
        if text.is_empty() {
            String::new()
        } else {
            format!("{}text={}", sep, percent_encode(text))
        }
    };
    match method {
        "app" => format!("whatsapp://send?phone={}{}", phone, text_part('&')),
        "web" => format!("https://web.whatsapp.com/send?phone={}{}", phone, text_part('&')),
        _ => format!("https://wa.me/{}{}", phone, text_part('?')),
    }
}

/// Reads Chromium's `Local State` JSON and lists the profiles it knows about.
fn parse_profiles(local_state_json: &str) -> Vec<BrowserProfile> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(local_state_json) else {
        return Vec::new();
    };
    let Some(cache) = root.pointer("/profile/info_cache").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut profiles: Vec<BrowserProfile> = cache
        .iter()
        .map(|(dir, info)| {
            let text = |key: &str| info.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let name = text("name");
            BrowserProfile {
                dir: dir.clone(),
                name: if name.is_empty() { dir.clone() } else { name },
                email: text("user_name"),
            }
        })
        .collect();
    profiles.sort_by(|a, b| (a.dir != "Default", &a.dir).cmp(&(b.dir != "Default", &b.dir)));
    profiles
}

fn read_profiles(data_dir: &Path) -> Vec<BrowserProfile> {
    std::fs::read_to_string(data_dir.join("Local State"))
        .map(|json| parse_profiles(&json))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Platform pieces
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
fn discover_browsers() -> Vec<InstalledBrowser> {
    let env_path = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let program_files = env_path("ProgramFiles");
    let program_files_x86 = env_path("ProgramFiles(x86)");
    let local = env_path("LOCALAPPDATA");

    let join_all = |bases: Vec<Option<&PathBuf>>, rel: &str| -> Vec<PathBuf> {
        bases.into_iter().flatten().map(|b| b.join(rel)).collect()
    };

    let defs: Vec<(&'static str, &'static str, Vec<PathBuf>, Option<PathBuf>)> = vec![
        (
            "chrome",
            "Google Chrome",
            join_all(
                vec![program_files.as_ref(), program_files_x86.as_ref(), local.as_ref()],
                r"Google\Chrome\Application\chrome.exe",
            ),
            local.as_ref().map(|l| l.join(r"Google\Chrome\User Data")),
        ),
        (
            "edge",
            "Microsoft Edge",
            join_all(
                vec![program_files_x86.as_ref(), program_files.as_ref()],
                r"Microsoft\Edge\Application\msedge.exe",
            ),
            local.as_ref().map(|l| l.join(r"Microsoft\Edge\User Data")),
        ),
        (
            "brave",
            "Brave",
            join_all(
                vec![program_files.as_ref(), program_files_x86.as_ref(), local.as_ref()],
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ),
            local.as_ref().map(|l| l.join(r"BraveSoftware\Brave-Browser\User Data")),
        ),
    ];

    defs.into_iter()
        .filter_map(|(id, name, exes, data_dir)| {
            let exe = exes.into_iter().find(|p| p.is_file())?;
            Some(InstalledBrowser { id, name, exe, data_dir: data_dir? })
        })
        .collect()
}

#[cfg(not(windows))]
fn discover_browsers() -> Vec<InstalledBrowser> {
    Vec::new()
}

/// WhatsApp Desktop registers the `whatsapp:` protocol (the Microsoft Store build does too).
/// Without the key ShellExecute would pop a "get an app" dialog instead of failing, so we check.
#[cfg(windows)]
fn desktop_app_installed() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg")
        .args(["query", r"HKEY_CLASSES_ROOT\whatsapp"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn desktop_app_installed() -> bool {
    true
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn launch_url(url: &str) -> Result<(), String> {
    open::that_detached(url).map_err(|e| format!("Gagal membuka WhatsApp: {e}"))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn launch_url(_url: &str) -> Result<(), String> {
    Err("Perintah ini hanya untuk aplikasi desktop.".to_string())
}

#[cfg(windows)]
fn spawn_browser(browser: &InstalledBrowser, profile: &str, url: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new(&browser.exe);
    if !profile.is_empty() {
        cmd.arg(format!("--profile-directory={profile}"));
    }
    cmd.arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Gagal membuka {}: {e}", browser.name))
}

#[cfg(not(windows))]
fn spawn_browser(browser: &InstalledBrowser, _profile: &str, _url: &str) -> Result<(), String> {
    Err(format!("Memilih profil {} hanya didukung di Windows.", browser.name))
}

fn open_blocking(req: OpenWhatsAppRequest) -> Result<(), String> {
    if !valid_phone(&req.phone) {
        return Err("Nomor WhatsApp tidak valid. Pakai kode negara, contoh 6281234567890.".to_string());
    }
    let url = build_url(&req.method, &req.phone, &req.text);
    if url.len() > MAX_URL_LEN {
        return Err("Pesan terlalu panjang untuk dikirim lewat tautan WhatsApp. Persingkat pesannya.".to_string());
    }

    match req.method.as_str() {
        "web" => {
            let browsers = discover_browsers();
            let browser = browsers
                .iter()
                .find(|b| b.id == req.browser)
                .ok_or_else(|| "Browser untuk WhatsApp Web tidak ditemukan di komputer ini.".to_string())?;
            if !req.profile.is_empty() && !read_profiles(&browser.data_dir).iter().any(|p| p.dir == req.profile) {
                return Err(format!(
                    "Profil \"{}\" tidak ada lagi di {}. Pilih ulang profil di Pengaturan > WhatsApp.",
                    req.profile, browser.name
                ));
            }
            spawn_browser(browser, &req.profile, &url)
        }
        "app" => {
            if !desktop_app_installed() {
                return Err(
                    "Aplikasi WhatsApp Desktop belum terpasang di komputer ini. Pasang dari Microsoft Store, \
                     atau pakai metode WhatsApp Web."
                        .to_string(),
                );
            }
            launch_url(&url)
        }
        _ => launch_url(&url),
    }
}

// ---------------------------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn open_whatsapp(request: OpenWhatsAppRequest) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || open_blocking(request))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_whatsapp_capabilities() -> Result<WhatsAppCapabilities, String> {
    tauri::async_runtime::spawn_blocking(|| WhatsAppCapabilities {
        desktop_app_installed: desktop_app_installed(),
        browsers: discover_browsers()
            .into_iter()
            .map(|b| WhatsAppBrowser {
                id: b.id.to_string(),
                name: b.name.to_string(),
                profiles: read_profiles(&b.data_dir),
            })
            .collect(),
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_must_be_8_to_15_digits() {
        assert!(valid_phone("6281234567890"));
        assert!(valid_phone("12345678"));
        assert!(!valid_phone("1234567"));
        assert!(!valid_phone("1234567890123456"));
        assert!(!valid_phone("62812 3456"));
        assert!(!valid_phone("+6281234567890"));
        assert!(!valid_phone(""));
    }

    #[test]
    fn percent_encoding_covers_url_breaking_characters() {
        assert_eq!(percent_encode("a b&c#d"), "a%20b%26c%23d");
        assert_eq!(percent_encode("baris1\nbaris2"), "baris1%0Abaris2");
        assert_eq!(percent_encode("Rp 10.000 ~ ok-_"), "Rp%2010.000%20~%20ok-_");
        // Multi-byte UTF-8 is encoded byte by byte.
        assert_eq!(percent_encode("é"), "%C3%A9");
    }

    #[test]
    fn urls_have_the_right_shape_per_method() {
        assert_eq!(build_url("default", "6281", "halo"), "https://wa.me/6281?text=halo");
        assert_eq!(build_url("default", "6281", ""), "https://wa.me/6281");
        assert_eq!(build_url("app", "6281", "a&b"), "whatsapp://send?phone=6281&text=a%26b");
        assert_eq!(build_url("app", "6281", ""), "whatsapp://send?phone=6281");
        assert_eq!(
            build_url("web", "6281", "hi"),
            "https://web.whatsapp.com/send?phone=6281&text=hi"
        );
        // Unknown methods fall back to the universal link.
        assert_eq!(build_url("whatever", "6281", ""), "https://wa.me/6281");
    }

    #[test]
    fn the_ampersand_that_broke_cmd_start_stays_intact_in_the_url() {
        // The old `cmd /C start` opener would have cut this at the first `&`.
        let url = build_url("app", "6281234567890", "halo");
        assert!(url.contains("&text=halo"));
    }

    #[test]
    fn chromium_profiles_are_parsed_default_first() {
        let json = r#"{"profile":{"info_cache":{
            "Profile 2":{"name":"Toko","user_name":"toko@example.com"},
            "Default":{"name":"Pribadi"},
            "Profile 1":{"name":"","user_name":""}
        }}}"#;
        let profiles = parse_profiles(json);
        let dirs: Vec<&str> = profiles.iter().map(|p| p.dir.as_str()).collect();
        assert_eq!(dirs, vec!["Default", "Profile 1", "Profile 2"]);
        assert_eq!(profiles[0].name, "Pribadi");
        assert_eq!(profiles[1].name, "Profile 1"); // blank name falls back to the folder name
        assert_eq!(profiles[2].email, "toko@example.com");
    }

    #[test]
    fn broken_local_state_yields_no_profiles() {
        assert!(parse_profiles("not json").is_empty());
        assert!(parse_profiles("{}").is_empty());
    }

    #[test]
    fn invalid_phone_is_rejected_before_anything_launches() {
        let err = open_blocking(OpenWhatsAppRequest {
            phone: "abc".into(),
            text: String::new(),
            method: "default".into(),
            browser: String::new(),
            profile: String::new(),
        })
        .unwrap_err();
        assert!(err.contains("tidak valid"));
    }

    #[test]
    fn overlong_messages_are_rejected_instead_of_silently_truncated() {
        let err = open_blocking(OpenWhatsAppRequest {
            phone: "6281234567890".into(),
            text: "x".repeat(3000),
            method: "default".into(),
            browser: String::new(),
            profile: String::new(),
        })
        .unwrap_err();
        assert!(err.contains("terlalu panjang"));
    }

    /// Diagnostic, not part of the normal run: `cargo test --lib local_whatsapp_setup -- --ignored --nocapture`
    /// prints what this machine reports. It only reads the registry and browser profile files.
    #[test]
    #[ignore]
    fn local_whatsapp_setup() {
        println!("whatsapp: protocol registered = {}", desktop_app_installed());
        for b in discover_browsers() {
            println!("browser {} ({}) -> {}", b.id, b.name, b.exe.display());
            for p in read_profiles(&b.data_dir) {
                println!("  profile dir={:<10} name={:?} has_email={}", p.dir, p.name, !p.email.is_empty());
            }
        }
    }

    #[test]
    fn web_method_refuses_an_unknown_browser() {
        let err = open_blocking(OpenWhatsAppRequest {
            phone: "6281234567890".into(),
            text: String::new(),
            method: "web".into(),
            browser: "C:\\evil.exe".into(),
            profile: String::new(),
        })
        .unwrap_err();
        assert!(err.contains("tidak ditemukan"));
    }
}
