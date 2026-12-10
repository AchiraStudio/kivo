use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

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

fn pick_windows_installer(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    let is_valid = |name: &str, ext: &str| {
        let lower = name.to_lowercase();
        lower.ends_with(ext) && !lower.contains(".sig") && !lower.contains(".sha256")
    };

    assets
        .iter()
        .find(|a| is_valid(&a.name, ".exe"))
        .or_else(|| assets.iter().find(|a| is_valid(&a.name, ".msi")))
}

#[tauri::command]
pub async fn check_for_updates() -> Result<UpdateCheckResult, String> {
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
    let best_asset = pick_windows_installer(&release.assets);

    let (download_url, asset_name, asset_size) = if let Some(asset) = best_asset {
        (Some(asset.browser_download_url.clone()), Some(asset.name.clone()), asset.size)
    } else {
        (None, None, 0)
    };

    let tag_name = release.tag_name.clone();
    let release_title = release.name.unwrap_or_else(|| tag_name.clone());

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
    })
}

#[tauri::command]
pub async fn download_and_install_update(
    download_url: String,
    asset_name: String,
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

    // Windows: install silently (no installer window), then start the new version.
    // A small hidden batch script does this after we exit, so the installer can
    // replace kivo.exe, and the app comes back on its own.
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let exe = std::env::current_exe()
            .map_err(|e| format!("Gagal membaca lokasi aplikasi: {}", e))?;
        let is_msi = asset_name.to_lowercase().ends_with(".msi");
        let install_cmd = if is_msi {
            format!("start /wait \"\" msiexec /i \"{}\" /qn /norestart", file_path.display())
        } else {
            // NSIS: /S = silent, /UPDATE = keep the existing install location and settings.
            format!("start /wait \"\" \"{}\" /S /UPDATE", file_path.display())
        };
        let script = format!(
            "@echo off\r\ntimeout /t 2 /nobreak >nul\r\n{install}\r\nstart \"\" \"{exe}\"\r\ndel \"%~f0\"\r\n",
            install = install_cmd,
            exe = exe.display()
        );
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
        let picked = pick_windows_installer(&assets).expect("should find installer");
        assert_eq!(picked.name, "Kivo_1.5.2_x64-setup.exe");

        let msi_only = vec![assets[0].name.clone(), assets[1].name.clone()]
            .into_iter()
            .map(|name| GithubAsset {
                name,
                browser_download_url: "https://example.com/x".to_string(),
                size: 100,
            })
            .collect::<Vec<_>>();
        let fallback = pick_windows_installer(&msi_only).expect("should fall back to msi");
        assert_eq!(fallback.name, "Kivo_1.5.2_x64_en-US.msi");
    }
}
