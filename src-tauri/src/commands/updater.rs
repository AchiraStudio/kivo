use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// What a previous install attempt left behind when the app came back on the old version.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FailedInstall {
    pub version: String,
    pub installer_path: String,
    pub log: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    version: String,
    installer_path: String,
}

fn pending_file(app: &AppHandle) -> Option<PathBuf> {
    crate::db::connection::data_dir(app).ok().map(|d| d.join("update-pending.json"))
}

fn install_log() -> PathBuf {
    std::env::temp_dir().join("kivo-update.log")
}

/// The install the app is running from was done for every user of the PC (MSI, Program Files).
fn is_per_machine_install(exe: &std::path::Path) -> bool {
    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|v| std::env::var_os(v))
        .any(|dir| exe.starts_with(dir))
}

/// If the last install never took (the app starts again on an older version), say so; clear the note once it did.
fn failed_install(app: &AppHandle, current: &str) -> Option<FailedInstall> {
    let path = pending_file(app)?;
    let pending: Pending = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    if !is_version_newer(&pending.version, current) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let log = std::fs::read_to_string(install_log()).unwrap_or_default();
    let tail: String = log.chars().rev().take(1200).collect::<Vec<_>>().into_iter().rev().collect();
    Some(FailedInstall { version: pending.version, installer_path: pending.installer_path, log: tail })
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UpdateCheckResult {
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_title: String,
    pub release_notes: String,
    pub published_at: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: u64,
    /// Set when an earlier automatic install did not take effect.
    #[serde(default)]
    pub failed_install: Option<FailedInstall>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProgressPayload {
    pub downloaded: u64,
    pub total: u64,
    pub percentage: f32,
    pub status: String,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

fn parse_semver(v: &str) -> Vec<u32> {
    let clean = v.trim_start_matches('v').trim_start_matches('V');
    clean
        .split(|c: char| c == '.' || c == '-' || c == '+')
        .filter_map(|part| part.parse::<u32>().ok())
        .collect()
}

fn is_version_newer(latest: &str, current: &str) -> bool {
    let l_parts = parse_semver(latest);
    let c_parts = parse_semver(current);

    let max_len = l_parts.len().max(c_parts.len());
    for i in 0..max_len {
        let l = l_parts.get(i).copied().unwrap_or(0);
        let c = c_parts.get(i).copied().unwrap_or(0);
        if l > c {
            return true;
        } else if l < c {
            return false;
        }
    }
    false
}

/// The installer must be the same kind as the install being replaced: an .exe over an .msi install lands in a
/// different folder, and the app then restarts from the old copy and asks for the update again.
fn pick_windows_installer(assets: &[GithubAsset], prefer_msi: bool) -> Option<&GithubAsset> {
    let is_valid = |name: &str, ext: &str| {
        let lower = name.to_lowercase();
        lower.ends_with(ext) && !lower.contains(".sig") && !lower.contains(".sha256")
    };
    let find = |ext: &str| assets.iter().find(|a| is_valid(&a.name, ext));
    if prefer_msi {
        find(".msi").or_else(|| find(".exe"))
    } else {
        find(".exe").or_else(|| find(".msi"))
    }
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<UpdateCheckResult, String> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let url = "https://api.github.com/repos/AchiraStudio/kivo/releases/latest";

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let res = client
        .get(url)
        .header("User-Agent", "Kivo-App-Updater")
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|e| format!("Koneksi ke GitHub Release gagal: {}", e))?;

    if !res.status().is_success() {
        return Err(format!("GitHub API mengembalikan status: {}", res.status()));
    }

    let release: GithubRelease = res
        .json()
        .await
        .map_err(|e| format!("Gagal memproses data release dari GitHub: {}", e))?;

    let latest_version = release.tag_name.trim_start_matches('v').trim_start_matches('V').to_string();
    let has_update = is_version_newer(&latest_version, &current_version);

    // Prefer platform-appropriate installer (.apk on Android, NSIS .exe with .msi fallback on Windows)
    #[cfg(target_os = "android")]
    let best_asset = release.assets.iter().find(|a| {
        let lower = a.name.to_lowercase();
        lower.ends_with(".apk") && !lower.contains(".sig") && !lower.contains(".sha256")
    });

    #[cfg(not(target_os = "android"))]
    let best_asset = pick_windows_installer(
        &release.assets,
        std::env::current_exe().map(|e| is_per_machine_install(&e)).unwrap_or(false),
    );

    let (download_url, asset_name, asset_size) = if let Some(asset) = best_asset {
        (Some(asset.browser_download_url.clone()), Some(asset.name.clone()), asset.size)
    } else {
        (None, None, 0)
    };

    let tag_name = release.tag_name.clone();
    let release_title = release.name.unwrap_or_else(|| tag_name.clone());

    let failed = failed_install(&app, &current_version);
    Ok(UpdateCheckResult {
        has_update,
        current_version,
        latest_version: tag_name,
        release_title,
        release_notes: release.body.unwrap_or_default(),
        published_at: release.published_at.unwrap_or_default(),
        download_url,
        asset_name,
        asset_size,
        failed_install: failed,
    })
}

#[tauri::command]
pub async fn download_and_install_update(
    download_url: String,
    asset_name: String,
    version: Option<String>,
    app: AppHandle,
) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;

    let mut res = client
        .get(&download_url)
        .header("User-Agent", "Kivo-App-Updater")
        .send()
        .await
        .map_err(|e| format!("Gagal memulai unduhan: {}", e))?;

    if !res.status().is_success() {
        return Err(format!("Gagal mengunduh file: HTTP {}", res.status()));
    }

    let total_size = res.content_length().unwrap_or(0);
    let temp_dir = std::env::temp_dir();
    let file_path: PathBuf = temp_dir.join(&asset_name);

    let mut file = tokio::fs::File::create(&file_path)
        .await
        .map_err(|e| format!("Gagal membuat file sementara: {}", e))?;

    let mut downloaded: u64 = 0;

    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Gagal membaca data unduhan: {}", e))? {
        downloaded += chunk.len() as u64;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Gagal menulis data ke file: {}", e))?;

        let percentage = if total_size > 0 {
            (downloaded as f32 / total_size as f32) * 100.0
        } else {
            0.0
        };

        let _ = app.emit(
            "updater://progress",
            ProgressPayload {
                downloaded,
                total: total_size,
                percentage,
                status: "downloading".to_string(),
            },
        );
    }

    file.flush().await.map_err(|e| format!("Gagal menyimpan file: {}", e))?;
    drop(file);

    let _ = app.emit(
        "updater://progress",
        ProgressPayload {
            downloaded,
            total: total_size,
            percentage: 100.0,
            status: "ready".to_string(),
        },
    );

    // Launch the downloaded installer
    #[cfg(target_os = "android")]
    {
        let _ = (&file_path, &app);
        return Ok(format!(
            "File pembaruan {} siap diunduh melalui browser Android Anda.",
            asset_name
        ));
    }

    // Windows: install, then start the new version. A small hidden batch script does this after we exit, so the
    // installer can replace kivo.exe and the app comes back on its own.
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let exe = std::env::current_exe()
            .map_err(|e| format!("Gagal membaca lokasi aplikasi: {}", e))?;
        let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let is_msi = asset_name.to_lowercase().ends_with(".msi");
        let install_cmd = if is_msi {
            // Per-machine installs need administrator rights: /passive shows the progress and the permission prompt.
            format!("start /wait \"\" msiexec /i \"{}\" /passive /norestart", file_path.display())
        } else {
            // NSIS: /S = silent, /UPDATE = keep settings, /D = install exactly where this copy runs (must be last).
            format!("start /wait \"\" \"{}\" /S /UPDATE /D={}", file_path.display(), dir.display())
        };

        // Remember what we are installing: if the app comes back on an older version, the next check reports it.
        let wanted = version
            .clone()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                asset_name
                    .split('_')
                    .find(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit()) && p.contains('.'))
                    .map(str::to_string)
            })
            .unwrap_or_default();
        if let Some(marker) = pending_file(&app) {
            let note = Pending { version: wanted, installer_path: file_path.display().to_string() };
            let _ = std::fs::write(marker, serde_json::to_string(&note).unwrap_or_default());
        }

        let pid = std::process::id();
        let log = install_log();
        let script = build_script(pid, &log, &file_path, &install_cmd, &exe);
        let script_path = temp_dir.join("kivo-update.cmd");
        std::fs::write(&script_path, script)
            .map_err(|e| format!("Gagal menyiapkan skrip pembaruan: {}", e))?;

        std::process::Command::new("cmd")
            .arg("/C")
            .arg(&script_path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Gagal menjalankan pembaruan: {}", e))?;
    }

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        std::process::Command::new("open")
            .arg(&file_path)
            .spawn()
            .map_err(|e| format!("Gagal membuka installer: {}", e))?;
    }

    #[cfg(not(target_os = "android"))]
    {
        // Delay briefly then exit the current process so the installer can update the files
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            app_clone.exit(0);
        });

        Ok(format!("Pembaruan {} sedang dipasang. Kivo akan terbuka kembali otomatis.", asset_name))
    }
}

/// (`timeout` refuses to run without a console, so the pauses use ping.)
/// The hidden script that waits for Kivo to close, runs the installer, logs what happened and starts Kivo again.
fn build_script(pid: u32, log: &std::path::Path, file: &std::path::Path, install: &str, exe: &std::path::Path) -> String {
    format!(
        "@echo off\r\nset LOG=\"{log}\"\r\necho [%date% %time%] menunggu Kivo (pid {pid}) tutup > %LOG%\r\nset /a tries=0\r\n:wait\r\n\
         tasklist /FI \"PID eq {pid}\" /NH /FO CSV 2>nul | find \"\"\"{pid}\"\"\" >nul\r\nif errorlevel 1 goto go\r\nset /a tries+=1\r\n\
         if %tries% geq 20 taskkill /F /PID {pid} >nul 2>&1\r\nif %tries% geq 20 goto go\r\nping -n 2 127.0.0.1 >nul\r\ngoto wait\r\n:go\r\n\
         ping -n 2 127.0.0.1 >nul\r\necho [%date% %time%] memasang {file} >> %LOG%\r\n{install}\r\n\
         echo [%date% %time%] installer selesai, kode %errorlevel% >> %LOG%\r\nstart \"\" \"{exe}\"\r\ndel \"%~f0\"\r\n",
        log = log.display(),
        pid = pid,
        file = file.display(),
        install = install,
        exe = exe.display()
    )
}

/// The visible fallback when the automatic install did not take: opens the downloaded installer like a double click.
#[tauri::command]
pub fn run_installer_manually(path: String) -> Result<(), String> {
    let file = PathBuf::from(&path);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    let ours = file.parent().map(|p| p == std::env::temp_dir()).unwrap_or(false)
        && name.starts_with("kivo")
        && (name.ends_with(".exe") || name.ends_with(".msi"));
    if !ours || !file.is_file() {
        return Err("Berkas pembaruan tidak ditemukan. Unduh ulang dari tombol Perbarui.".into());
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        open::that(&file).map_err(|e| format!("Gagal membuka installer: {}", e))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Err("Tidak tersedia di perangkat ini".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_bumps() {
        assert!(is_version_newer("v1.5.2", "1.5.0"));
        assert!(is_version_newer("1.5.2", "1.5.1"));
        assert!(!is_version_newer("v1.5.2", "1.5.2"));
        assert!(!is_version_newer("1.5.0", "1.5.2"));
        assert!(is_version_newer("2.0.0", "1.9.9"));
    }

    #[test]
    fn installer_picker_prefers_exe_and_ignores_signatures() {
        let assets = vec![
            GithubAsset {
                name: "Kivo_1.5.2_x64-setup.exe.sig".to_string(),
                browser_download_url: "https://example.com/sig".to_string(),
                size: 128,
            },
            GithubAsset {
                name: "Kivo_1.5.2_x64_en-US.msi".to_string(),
                browser_download_url: "https://example.com/msi".to_string(),
                size: 12000,
            },
            GithubAsset {
                name: "Kivo_1.5.2_x64-setup.exe".to_string(),
                browser_download_url: "https://example.com/exe".to_string(),
                size: 8000,
            },
        ];
        let picked = pick_windows_installer(&assets, false).expect("should find installer");
        assert_eq!(pick_windows_installer(&assets, true).unwrap().name, "Kivo_1.5.2_x64_en-US.msi", "an MSI install is updated with the MSI");
        assert_eq!(picked.name, "Kivo_1.5.2_x64-setup.exe");

        let msi_only = vec![assets[0].name.clone(), assets[1].name.clone()]
            .into_iter()
            .map(|name| GithubAsset {
                name,
                browser_download_url: "https://example.com/x".to_string(),
                size: 100,
            })
            .collect::<Vec<_>>();
        let fallback = pick_windows_installer(&msi_only, false).expect("should fall back to msi");
        assert_eq!(fallback.name, "Kivo_1.5.2_x64_en-US.msi");
    }

    #[cfg(windows)]
    #[test]
    fn the_update_script_waits_installs_logs_and_restarts() {
        let dir = std::env::temp_dir().join(format!("kivo-script-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("update.log");
        // A "installer" and a "Kivo" that only leave a trace; the pid is one that is already gone.
        let installer = dir.join("setup.cmd");
        std::fs::write(&installer, "@echo off\r\necho installed > \"%~dp0installed.txt\"\r\n").unwrap();
        let app = dir.join("app.cmd");
        std::fs::write(&app, "@echo off\r\necho started > \"%~dp0started.txt\"\r\nexit\r\n").unwrap();
        let install = format!("call \"{}\"", installer.display());
        let script = dir.join("run.cmd");
        std::fs::write(&script, build_script(4_000_000, &log, &installer, &install, &app)).unwrap();

        let status = std::process::Command::new("cmd")
            .arg("/C")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        let _ = status;
        std::thread::sleep(Duration::from_millis(1500));
        assert!(dir.join("installed.txt").exists(), "installer ran");
        assert!(dir.join("started.txt").exists(), "app started again");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("installer selesai, kode 0"), "{text}");
        assert!(!script.exists(), "the script removes itself");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
