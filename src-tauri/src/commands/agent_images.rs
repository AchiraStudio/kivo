//! Pictures attached to a chat message: checked, kept on disk next to the chat, and handed to each CLI
//! in the way it accepts them.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;
use tauri::AppHandle;
use uuid::Uuid;

pub const MAX_IMAGES: usize = 6;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// A picture as it comes from the window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageIn {
    pub name: String,
    pub mime: String,
    /// Base64, without a `data:` prefix.
    pub data: String,
}

/// A picture that has been checked and written to disk.
#[derive(Debug, Clone)]
pub struct Saved {
    pub name: String,
    pub mime: String,
    pub data: String,
    /// File name inside the chat's picture folder.
    pub file: String,
    pub path: PathBuf,
}

/// The kind of picture the bytes really are, whatever the sender claims.
pub fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(("image/png", "png")),
        [0xFF, 0xD8, 0xFF, ..] => Some(("image/jpeg", "jpg")),
        [b'G', b'I', b'F', b'8', ..] => Some(("image/gif", "gif")),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(("image/webp", "webp")),
        _ => None,
    }
}

pub(crate) fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).take(80).collect();
    if cleaned.trim().is_empty() { "gambar".into() } else { cleaned }
}

pub(crate) fn images_dir(app: &AppHandle, session_id: &str) -> Result<PathBuf, String> {
    if session_id.is_empty() || !session_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err("Chat tidak valid".into());
    }
    Ok(super::agent::ai_dir(app, "images")?.join(session_id))
}

pub fn decode(images: &[ImageIn]) -> Result<Vec<(String, &'static str, &'static str, Vec<u8>)>, String> {
    if images.len() > MAX_IMAGES {
        return Err(format!("Maksimal {} gambar per pesan", MAX_IMAGES));
    }
    images
        .iter()
        .map(|image| {
            let raw = image.data.split_once(',').filter(|(head, _)| head.starts_with("data:")).map_or(image.data.as_str(), |(_, d)| d);
            let bytes = STANDARD.decode(raw.trim()).map_err(|_| format!("{} bukan gambar yang valid", image.name))?;
            if bytes.len() > MAX_BYTES {
                return Err(format!("{} terlalu besar (maksimal 8 MB)", image.name));
            }
            let (mime, ext) = sniff(&bytes).ok_or_else(|| format!("{} bukan PNG, JPG, WEBP atau GIF", image.name))?;
            Ok((clean_name(&image.name), mime, ext, bytes))
        })
        .collect()
}

pub fn save(app: &AppHandle, session_id: &str, images: &[ImageIn]) -> Result<Vec<Saved>, String> {
    let decoded = decode(images)?;
    if decoded.is_empty() {
        return Ok(Vec::new());
    }
    let dir = images_dir(app, session_id)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    decoded
        .into_iter()
        .map(|(name, mime, ext, bytes)| {
            let file = format!("{}.{}", Uuid::new_v4().simple(), ext);
            let path = dir.join(&file);
            std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
            Ok(Saved { name, mime: mime.into(), data: STANDARD.encode(&bytes), file, path })
        })
        .collect()
}

pub fn remove_all(app: &AppHandle, session_id: &str) {
    if let Ok(dir) = images_dir(app, session_id) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A picture of a chat as a `data:` URL, for showing it in the window.
#[tauri::command]
pub fn agent_image(app: AppHandle, session_id: String, file: String) -> Result<String, String> {
    let plain = !file.is_empty()
        && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        && !file.contains("..");
    if !plain {
        return Err("Nama file tidak valid".into());
    }
    let bytes = std::fs::read(images_dir(&app, &session_id)?.join(&file)).map_err(|_| "Gambar tidak ditemukan".to_string())?;
    let (mime, _) = sniff(&bytes).ok_or("Bukan gambar")?;
    Ok(format!("data:{};base64,{}", mime, STANDARD.encode(bytes)))
}

/// Addresses that belong to this PC or its network: a link to one is never fetched.
pub fn is_private_host(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".internal") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
        Err(_) => false,
    }
}

/// Download a picture from a web link, for pasting a link instead of the picture itself.
#[tauri::command]
pub async fn agent_fetch_image(url: String) -> Result<ImageIn, String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|_| "Link tidak valid".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Hanya link http atau https".into());
    }
    let host = parsed.host_str().ok_or("Link tidak valid")?;
    if is_private_host(host) {
        return Err("Link ke jaringan lokal tidak diambil".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        // A redirect could lead somewhere local, so each hop is checked.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() > 4 || attempt.url().host_str().map_or(true, is_private_host) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(parsed.clone())
        .header("User-Agent", "Mozilla/5.0 (Kivo)")
        .send()
        .await
        .map_err(|_| "Gagal mengunduh gambar".to_string())?;
    if !response.status().is_success() {
        return Err(format!("Gambar tidak bisa diunduh (kode {})", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("Gambar terlalu besar (maksimal 8 MB)".into());
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Unduhan terputus".to_string())? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return Err("Gambar terlalu besar (maksimal 8 MB)".into());
        }
    }
    let (mime, ext) = sniff(&bytes).ok_or("Link ini bukan gambar")?;
    let stem = parsed.path_segments().and_then(|s| s.last()).filter(|s| !s.is_empty()).unwrap_or("gambar");
    let name = if stem.contains('.') { stem.to_string() } else { format!("{}.{}", stem, ext) };
    Ok(ImageIn { name: clean_name(&name), mime: mime.into(), data: STANDARD.encode(bytes) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn input(bytes: &[u8]) -> ImageIn {
        ImageIn { name: "a/b:c.png".into(), mime: "image/png".into(), data: STANDARD.encode(bytes) }
    }

    #[test]
    fn the_real_kind_of_picture_wins_over_the_claimed_one() {
        assert_eq!(sniff(&PNG), Some(("image/png", "png")));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(("image/webp", "webp")));
        assert_eq!(sniff(b"<svg onload=alert(1)>"), None);
        let fake = decode(&[input(b"MZ this is a program")]);
        assert!(fake.unwrap_err().contains("bukan PNG"));
    }

    #[test]
    fn names_are_cleaned_and_a_data_prefix_is_accepted() {
        let mut image = input(&PNG);
        image.data = format!("data:image/png;base64,{}", image.data);
        let out = decode(&[image]).unwrap();
        assert_eq!(out[0].0, "abc.png");
        assert_eq!(out[0].1, "image/png");
    }

    #[test]
    fn too_many_or_too_big_pictures_are_refused() {
        let many: Vec<ImageIn> = (0..MAX_IMAGES + 1).map(|_| input(&PNG)).collect();
        assert!(decode(&many).unwrap_err().contains("Maksimal"));
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES + 1, 0);
        assert!(decode(&[input(&big)]).unwrap_err().contains("terlalu besar"));
        assert!(decode(&[ImageIn { name: "x".into(), mime: "image/png".into(), data: "***".into() }]).is_err());
    }

    #[test]
    fn links_into_the_local_network_are_not_fetched() {
        for host in ["localhost", "127.0.0.1", "10.1.2.3", "192.168.0.8", "172.20.0.1", "169.254.1.1", "[::1]", "printer.local", "0.0.0.0", "fd00::1"] {
            assert!(is_private_host(host), "{host}");
        }
        for host in ["example.com", "8.8.8.8", "images.unsplash.com", "172.32.0.1"] {
            assert!(!is_private_host(host), "{host}");
        }
    }
}
