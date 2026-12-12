//! Turns a file the user attaches into text the assistants can read: PDF, spreadsheets, Word and
//! PowerPoint files, and anything that is plain text. A file that is none of those is refused with
//! a clear reason rather than sent as noise.

use base64::{engine::general_purpose::STANDARD, Engine};
use calamine::{open_workbook_auto_from_rs, Data, Reader};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::PathBuf;
use tauri::AppHandle;
use uuid::Uuid;

pub const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_FILES: usize = 10;
/// Text extracted from a file is stored next to it; this only guards against a runaway export.
pub const MAX_TEXT_CHARS: usize = 3_000_000;
/// Assistants that cannot open files (Codex without its shell) get the words inside the message, up to this much.
const INLINE_CHARS: usize = 150_000;
const MAX_ROWS_PER_SHEET: usize = 3000;

#[derive(Debug, Serialize)]
pub struct FileText {
    pub name: String,
    pub text: String,
    /// What was done to the file, e.g. "3 sheet" or "dipotong".
    pub note: String,
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn decode_entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The words inside an Office XML part: each `end` tag closes a paragraph, text sits in `open` tags.
fn xml_text(xml: &str, text_tag: &str, paragraph_end: &str) -> String {
    let open = format!("<{}", text_tag);
    let close = format!("</{}>", text_tag);
    let mut out = String::new();
    let mut rest = xml;
    while let Some(next) = rest.find(|c| c == '<').map(|i| &rest[i..]) {
        if next.starts_with(&open) && next[open.len()..].starts_with(|c: char| c == '>' || c == ' ') {
            if let (Some(start), Some(end)) = (next.find('>'), next.find(&close)) {
                if start < end {
                    out.push_str(&decode_entities(&next[start + 1..end]));
                    rest = &next[end + close.len()..];
                    continue;
                }
            }
        } else if next.starts_with(paragraph_end) {
            out.push('\n');
        }
        rest = &next[1..];
    }
    out
}

fn zip_entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

fn docx(bytes: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "File Word ini rusak".to_string())?;
    let xml = zip_entry(&mut zip, "word/document.xml").ok_or("Isi dokumen Word tidak ditemukan")?;
    Ok(xml_text(&xml, "w:t", "</w:p>"))
}

fn pptx(bytes: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "File PowerPoint ini rusak".to_string())?;
    let mut slides: Vec<(u32, String)> = zip
        .file_names()
        .filter_map(|n| n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse::<u32>().ok().map(|i| (i, n.to_string())))
        .collect();
    slides.sort();
    let mut out = String::new();
    for (index, name) in slides {
        if let Some(xml) = zip_entry(&mut zip, &name) {
            out.push_str(&format!("--- Slide {} ---\n{}\n", index, xml_text(&xml, "a:t", "</a:p>")));
        }
    }
    Ok(out)
}

fn cell(value: &Data) -> String {
    match value {
        Data::Empty => String::new(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        other => other.to_string().replace(['\t', '\n', '\r'], " "),
    }
}

fn spreadsheet(bytes: &[u8]) -> Result<(String, String), String> {
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|e| format!("File Excel tidak bisa dibuka: {}", e))?;
    let names = book.sheet_names();
    let mut out = String::new();
    let mut cut = false;
    for name in &names {
        let Ok(range) = book.worksheet_range(name) else { continue };
        out.push_str(&format!("--- Sheet: {} ---\n", name));
        for (n, row) in range.rows().enumerate() {
            if n >= MAX_ROWS_PER_SHEET {
                out.push_str(&format!("(baris selanjutnya dipotong, total {} baris)\n", range.height()));
                cut = true;
                break;
            }
            let line = row.iter().map(cell).collect::<Vec<_>>().join("\t");
            if !line.trim().is_empty() {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    let note = format!("{} sheet{}", names.len(), if cut { ", baris dipotong" } else { "" });
    Ok((out, note))
}

fn pdf(bytes: &[u8]) -> Result<String, String> {
    let text = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes))
        .map_err(|_| "PDF ini tidak bisa dibaca".to_string())?
        .map_err(|_| "PDF ini tidak bisa dibaca (terkunci kata sandi atau rusak)".to_string())?;
    if text.trim().len() < 20 {
        return Err("PDF ini tidak berisi teks (mungkin hasil scan). Tempel halamannya sebagai gambar.".into());
    }
    Ok(text)
}

/// Plain text in any common encoding.
fn plain(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16(&units).ok();
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if body.contains(&0) {
        return None;
    }
    match std::str::from_utf8(body) {
        Ok(text) => Some(text.to_string()),
        // Old Windows exports (Excel CSV, Notepad) are often not UTF-8; those bytes still read fine as Latin-1.
        Err(_) => Some(body.iter().map(|&b| b as char).collect()),
    }
}

pub fn extract(name: &str, bytes: &[u8]) -> Result<FileText, String> {
    if bytes.is_empty() {
        return Err(format!("{} kosong", name));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{} terlalu besar (maksimal 50 MB)", name));
    }
    let mut note = String::new();
    let mut text = match extension(name).as_str() {
        "pdf" => pdf(bytes)?,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => {
            let (text, sheets) = spreadsheet(bytes)?;
            note = sheets;
            text
        }
        "docx" => docx(bytes)?,
        "pptx" => pptx(bytes)?,
        _ if bytes.starts_with(b"%PDF") => pdf(bytes)?,
        _ => plain(bytes).ok_or_else(|| {
            format!(
                "{} belum bisa dibaca AI. Yang didukung: PDF, Excel, Word, PowerPoint, gambar, dan file teks (CSV, TXT, JSON, dan sejenisnya).",
                name
            )
        })?,
    };
    if text.trim().is_empty() {
        return Err(format!("{} tidak berisi teks yang bisa dibaca", name));
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        text = text.chars().take(MAX_TEXT_CHARS).collect();
        note = if note.is_empty() { "dipotong".into() } else { format!("{}, dipotong", note) };
    }
    Ok(FileText { name: name.to_string(), text, note })
}

/// A file as it comes from the window; `data` is base64.
#[derive(Debug, Clone, Deserialize)]
pub struct FileIn {
    pub name: String,
    pub data: String,
}

/// A file kept on disk next to its chat.
#[derive(Debug, Clone)]
pub struct Saved {
    pub name: String,
    /// Name inside the chat's file folder.
    pub file: String,
    pub path: PathBuf,
    /// What an assistant should open: the original, or a text copy of a PDF, spreadsheet or Office file.
    pub read_path: PathBuf,
    pub text: Option<String>,
}

pub fn dir(app: &AppHandle, session_id: &str) -> Result<PathBuf, String> {
    if session_id.is_empty() || !session_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err("Chat tidak valid".into());
    }
    Ok(super::agent::ai_dir(app, "files")?.join(session_id))
}

fn needs_text_copy(name: &str, bytes: &[u8]) -> bool {
    matches!(extension(name).as_str(), "pdf" | "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" | "docx" | "pptx") || bytes.starts_with(b"%PDF")
}

/// Keep every attached file. Whatever its type, an assistant can open it by path, the same way it opens
/// any file on the PC; formats a text reader cannot open get a text copy beside them.
pub fn save(app: &AppHandle, session_id: &str, files: &[FileIn]) -> Result<Vec<Saved>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    if files.len() > MAX_FILES {
        return Err(format!("Maksimal {} file per pesan", MAX_FILES));
    }
    let folder = dir(app, session_id)?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut saved = Vec::new();
    for input in files {
        let name = super::agent_images::clean_name(&input.name);
        let bytes = STANDARD.decode(input.data.trim()).map_err(|_| format!("{} tidak bisa dibaca", name))?;
        if bytes.is_empty() {
            return Err(format!("{} kosong", name));
        }
        if bytes.len() > MAX_FILE_BYTES {
            return Err(format!("{} terlalu besar (maksimal 50 MB)", name));
        }
        let file = format!("{}-{}", &Uuid::new_v4().simple().to_string()[..8], name.replace(' ', "_"));
        let path = folder.join(&file);
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        let text = extract(&name, &bytes).ok().map(|f| f.text);
        let mut read_path = path.clone();
        if let (Some(text), true) = (&text, needs_text_copy(&name, &bytes)) {
            read_path = folder.join(format!("{}.txt", file));
            std::fs::write(&read_path, text).map_err(|e| e.to_string())?;
        }
        saved.push(Saved { name, file, path, read_path, text });
    }
    Ok(saved)
}

pub fn remove_all(app: &AppHandle, session_id: &str) {
    if let Ok(folder) = dir(app, session_id) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

fn slashes(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The sentence added to the message so the assistant knows about the files. Not shown in the chat.
pub fn note(files: &[Saved], inline_text: bool) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\n(The user attached files from their PC.");
    if inline_text {
        out.push_str(" Their text follows.)");
        for f in files {
            match &f.text {
                Some(text) => {
                    let cut: String = text.chars().take(INLINE_CHARS).collect();
                    out.push_str(&format!("\n\n--- {} ---\n{}", f.name, cut));
                }
                None => out.push_str(&format!("\n\n--- {} ---\n(not a text file, cannot be shown here)", f.name)),
            }
        }
        return out;
    }
    out.push_str(" Open each with your file reading tool:");
    for f in files {
        if f.read_path != f.path {
            out.push_str(&format!("\n- {}: {} (text copy of the original, which is {})", f.name, slashes(&f.read_path), slashes(&f.path)));
        } else {
            out.push_str(&format!("\n- {}: {}", f.name, slashes(&f.path)));
        }
    }
    out.push(')');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            for (name, body) in entries {
                writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                writer.write_all(body.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        buffer.into_inner()
    }

    #[test]
    fn word_text_keeps_paragraphs_and_entities() {
        let xml = r#"<w:document><w:body><w:p><w:r><w:t xml:space="preserve">Harga </w:t></w:r><w:r><w:t>A &amp; B</w:t></w:r></w:p><w:p><w:r><w:t>Baris dua</w:t></w:r></w:p></w:body></w:document>"#;
        let file = extract("surat.docx", &zip_with(&[("word/document.xml", xml)])).unwrap();
        assert_eq!(file.text.trim(), "Harga A & B\nBaris dua");
    }

    #[test]
    fn slides_come_out_in_order() {
        let slide = |t: &str| format!("<p:sld><a:p><a:r><a:t>{}</a:t></a:r></a:p></p:sld>", t);
        let zipped = zip_with(&[("ppt/slides/slide2.xml", &slide("Dua")), ("ppt/slides/slide10.xml", &slide("Sepuluh")), ("ppt/slides/slide1.xml", &slide("Satu"))]);
        let text = extract("a.pptx", &zipped).unwrap().text;
        let order: Vec<usize> = ["Satu", "Dua", "Sepuluh"].iter().map(|w| text.find(w).unwrap()).collect();
        assert!(order[0] < order[1] && order[1] < order[2]);
    }

    #[test]
    fn plain_text_in_common_encodings_is_read() {
        assert_eq!(extract("a.csv", b"\xEF\xBB\xBFnama;harga\nAspirin;5000").unwrap().text, "nama;harga\nAspirin;5000");
        assert_eq!(extract("a.txt", b"caf\xE9").unwrap().text, "caf\u{e9}");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Halo".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(extract("a.txt", &utf16).unwrap().text, "Halo");
    }

    #[test]
    fn programs_and_empty_files_are_refused_with_a_reason() {
        let err = extract("setup.exe", b"MZ\x90\x00\x03\x00\x00\x00").unwrap_err();
        assert!(err.contains("belum bisa dibaca"));
        assert!(extract("a.txt", b"").unwrap_err().contains("kosong"));
        assert!(extract("a.pdf", b"not really a pdf").is_err());
        assert!(extract("a.xlsx", b"not a workbook").is_err());
    }

    #[test]
    fn the_note_lists_paths_and_prefers_the_text_copy() {
        let path = PathBuf::from("C:\\k\\a\\f-data.xlsx");
        let copy = PathBuf::from("C:\\k\\a\\f-data.xlsx.txt");
        let files = vec![
            Saved { name: "data.xlsx".into(), file: "f-data.xlsx".into(), path: path.clone(), read_path: copy, text: Some("a\tb".into()) },
            Saved { name: "n.txt".into(), file: "f-n.txt".into(), path: PathBuf::from("C:\\k\\a\\f-n.txt"), read_path: PathBuf::from("C:\\k\\a\\f-n.txt"), text: Some("halo".into()) },
        ];
        let by_path = note(&files, false);
        assert!(by_path.contains("C:/k/a/f-data.xlsx.txt (text copy of the original"));
        assert!(by_path.contains("- n.txt: C:/k/a/f-n.txt"));
        let inline = note(&files, true);
        assert!(inline.contains("--- n.txt ---\nhalo"));
        assert!(note(&[], false).is_empty());
    }

    #[test]
    fn a_real_workbook_comes_out_as_rows() {
        let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Nama</t></is></c><c r="B1" t="inlineStr"><is><t>Stok</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Vitamin Z-9</t></is></c><c r="B2"><v>4242</v></c></row></sheetData></worksheet>"#;
        let zipped = zip_with(&[
            ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#),
            ("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
            ("xl/workbook.xml", r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Stok" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/worksheets/sheet1.xml", sheet),
        ]);
        let file = extract("stok obat.xlsx", &zipped).unwrap();
        assert!(file.text.contains("--- Sheet: Stok ---"), "{}", file.text);
        assert!(file.text.contains("Vitamin Z-9\t4242"), "{}", file.text);
        assert_eq!(file.note, "1 sheet");
    }

    #[test]
    fn a_real_pdf_gives_its_text() {
        let content = "BT /F1 18 Tf 20 100 Td (Laporan stok bulan Desember untuk apotek Kivo) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), content),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, body));
        }
        let xref = pdf.len();
        pdf.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
        for offset in offsets {
            pdf.push_str(&format!("{:010} 00000 n \n", offset));
        }
        pdf.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", objects.len() + 1, xref));
        let file = extract("laporan.pdf", pdf.as_bytes()).unwrap();
        assert!(file.text.contains("Laporan stok bulan Desember"), "{:?}", file.text);
    }

    #[test]
    fn very_long_text_is_cut() {
        let long = "x".repeat(MAX_TEXT_CHARS + 50);
        let file = extract("a.txt", long.as_bytes()).unwrap();
        assert_eq!(file.text.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(file.note, "dipotong");
    }
}
