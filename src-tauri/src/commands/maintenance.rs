use tauri::State;
use crate::AppState;

#[tauri::command]
pub async fn optimize_database(state: State<'_, AppState>) -> Result<String, String> {
    sqlx::query("PRAGMA optimize;")
        .execute(&state.db_pool)
        .await
        .map_err(|e| format!("Failed to optimize: {}", e))?;

    sqlx::query("VACUUM;")
        .execute(&state.db_pool)
        .await
        .map_err(|e| format!("Failed to vacuum: {}", e))?;

    sqlx::query("ANALYZE;")
        .execute(&state.db_pool)
        .await
        .map_err(|e| format!("Failed to analyze: {}", e))?;

    sqlx::query("DELETE FROM sync_queue WHERE synced_at IS NOT NULL AND synced_at < datetime('now', '-30 days');")
        .execute(&state.db_pool)
        .await
        .map_err(|e| format!("Failed to clean sync queue: {}", e))?;

    Ok("Database optimized and cleaned successfully!".to_string())
}

#[tauri::command]
pub async fn export_database(state: State<'_, AppState>, target_path: String) -> Result<String, String> {
    // If target file exists, remove it first because VACUUM INTO fails if file already exists
    let path = std::path::Path::new(&target_path);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }

    let sanitized_path = target_path.replace("'", "''");
    let sql = format!("VACUUM INTO '{}';", sanitized_path);
    sqlx::query(&sql)
        .execute(&state.db_pool)
        .await
        .map_err(|e| format!("Failed to export database: {}", e))?;

    Ok("Database exported successfully!".to_string())
}

#[tauri::command]
pub async fn open_devtools(#[allow(unused_variables)] webview: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(desktop)]
    {
        if webview.is_devtools_open() {
            webview.close_devtools();
        } else {
            webview.open_devtools();
        }
    }
    Ok(())
}

/// Turns PowerShell's `ConvertTo-Json` output into a list. PowerShell emits a bare object (not an
/// array) when there is exactly one printer, and nothing at all when there are none.
#[cfg(any(target_os = "windows", test))]
fn parse_printer_json(raw: &str) -> Result<Vec<serde_json::Value>, String> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Ok(vec![]);
    }
    let json_val: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| {
        let preview: String = trimmed.chars().take(300).collect();
        format!("JSON parse error: {} - raw: {}", e, preview)
    })?;
    Ok(match json_val {
        serde_json::Value::Array(arr) => arr,
        single => vec![single],
    })
}

/// PowerShell fallback for printer detection (used only if the spooler query fails or is empty).
#[cfg(target_os = "windows")]
fn powershell_printers() -> Result<Vec<serde_json::Value>, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // `Get-Printer` has no `Default` property (selecting it always yielded null), so the default
    // comes from Win32_Printer. UTF-8 output keeps accented printer names intact.
    let script = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
        $def = (Get-CimInstance Win32_Printer | Where-Object { $_.Default } | Select-Object -First 1).Name; \
        Get-Printer | Select-Object Name, DriverName, PortName, PrinterStatus, \
        @{Name='Default'; Expression={ $_.Name -eq $def }} | ConvertTo-Json -Depth 2";

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("tidak bisa menjalankan PowerShell: {}", e))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    parse_printer_json(&String::from_utf8_lossy(&output.stdout))
}

/// Detect system printers: the Windows spooler directly (PowerShell as fallback), or lpstat on
/// Linux/macOS.
#[tauri::command]
pub async fn list_printers() -> Result<Vec<serde_json::Value>, String> {
    #[cfg(target_os = "android")]
    {
        return Ok(vec![]);
    }

    #[cfg(target_os = "windows")]
    {
        // USB receipt printers found directly on the bus come first: they work with no driver.
        let mut all: Vec<serde_json::Value> = usbdirect::list()
            .iter()
            .map(|p| {
                serde_json::json!({
                    "Name": p.name,
                    "DriverName": format!("{} (USB langsung, tanpa driver)", p.description),
                    "PortName": "USB",
                    "PrinterStatus": 0,
                    "Default": false,
                })
            })
            .collect();
        return match spooler_printers() {
            Ok(mut spooled) => {
                all.append(&mut spooled);
                Ok(all)
            }
            Err(e) if all.is_empty() => Err(e),
            Err(_) => Ok(all),
        };
    }

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        use std::process::Command;
        let output = Command::new("lpstat")
            .args(["-p"])
            .output()
            .map_err(|e| format!("Failed to run lpstat: {}", e))?;

        let raw = String::from_utf8_lossy(&output.stdout);
        let printers: Vec<serde_json::Value> = raw
            .lines()
            .filter(|l| l.starts_with("printer "))
            .map(|l| {
                let name = l.split_whitespace().nth(1).unwrap_or("Unknown").to_string();
                let is_idle = l.contains("idle");
                serde_json::json!({
                    "Name": name,
                    "DriverName": "Unknown",
                    "PortName": "Unknown",
                    "PrinterStatus": if is_idle { 0 } else { 1 },
                    "Default": false
                })
            })
            .collect();
        Ok(printers)
    }
}

/// Printers known to the Windows spooler (PowerShell as fallback).
#[cfg(target_os = "windows")]
fn spooler_printers() -> Result<Vec<serde_json::Value>, String> {
    {
        // 1) Ask the Windows spooler directly. This is the same API printing uses, so if it can
        //    list a printer it can print to it, and it needs no PowerShell or PrintManagement
        //    module (missing on older Windows, blocked by some antivirus / policies).
        let native = winspool::list_printers();
        if let Ok(list) = &native {
            if !list.is_empty() {
                return Ok(list
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "Name": p.name,
                            "DriverName": p.driver,
                            "PortName": p.port,
                            "PrinterStatus": ui_printer_status(p.status),
                            "Default": p.is_default,
                        })
                    })
                    .collect());
            }
        }

        // 2) Fall back to PowerShell, and if that fails too, report BOTH reasons.
        match powershell_printers() {
            Ok(list) if !list.is_empty() => Ok(list),
            Ok(_) => native.map(|_| Vec::new()),
            Err(ps_err) => match native {
                Ok(_) => Ok(Vec::new()),
                Err(native_err) => Err(format!("{}; PowerShell: {}", native_err, ps_err)),
            },
        }
    }
}

/// Maps the Windows spooler status bit mask (PRINTER_STATUS_*) onto the small codes the UI
/// understands: 0 ready, 1 printing, 4 offline/error, 8 paused.
#[cfg(any(target_os = "windows", test))]
fn ui_printer_status(status: u32) -> u32 {
    const PAUSED: u32 = 0x0000_0001;
    const ERROR: u32 = 0x0000_0002;
    const PRINTING: u32 = 0x0000_0400;
    const OFFLINE: u32 = 0x0000_0080;
    const NOT_AVAILABLE: u32 = 0x0000_1000;
    const NO_TONER_OR_PAPER_OUT: u32 = 0x0000_0010 | 0x0000_0040;
    if status & (OFFLINE | ERROR | NOT_AVAILABLE | NO_TONER_OR_PAPER_OUT) != 0 {
        4
    } else if status & PAUSED != 0 {
        8
    } else if status & PRINTING != 0 {
        1
    } else {
        0
    }
}

/// Talks to USB receipt printers directly through Windows' built-in `usbprint` class driver, so no
/// vendor driver and no Windows printer queue are needed. Windows binds `usbprint` to any USB
/// printer on its own; we just open the device interface and write ESC/POS bytes to it.
#[cfg(target_os = "windows")]
mod usbdirect {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    /// GUID_DEVINTERFACE_USBPRINT
    const GUID_USBPRINT: Guid = Guid {
        d1: 0x28D7_8FAD,
        d2: 0x5A12,
        d3: 0x11D1,
        d4: [0xAE, 0x5B, 0x00, 0x00, 0xF8, 0x03, 0xA8, 0xC2],
    };

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct SpDevinfoData {
        cb_size: u32,
        class_guid: Guid,
        dev_inst: u32,
        reserved: usize,
    }

    const DIGCF_PRESENT: u32 = 0x02;
    const DIGCF_DEVICEINTERFACE: u32 = 0x10;
    const SPDRP_DEVICEDESC: u32 = 0x00;
    const SPDRP_FRIENDLYNAME: u32 = 0x0C;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ_WRITE: u32 = 0x3;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const INVALID_HANDLE: isize = -1;

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(class_guid: *const Guid, enumerator: *const u16, hwnd: isize, flags: u32) -> isize;
        fn SetupDiEnumDeviceInterfaces(
            set: isize,
            info: *const SpDevinfoData,
            guid: *const Guid,
            index: u32,
            out: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            set: isize,
            iface: *const SpDeviceInterfaceData,
            detail: *mut u8,
            size: u32,
            required: *mut u32,
            info: *mut SpDevinfoData,
        ) -> i32;
        fn SetupDiGetDeviceRegistryPropertyW(
            set: isize,
            info: *const SpDevinfoData,
            property: u32,
            reg_type: *mut u32,
            buf: *mut u8,
            size: u32,
            required: *mut u32,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(set: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: isize,
        ) -> isize;
        fn WriteFile(h: isize, buf: *const u8, len: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    #[derive(Debug, Clone)]
    pub struct UsbPrinter {
        /// What the UI shows and what gets saved as `printer_name`.
        pub name: String,
        pub description: String,
        pub path: String,
    }

    pub const NAME_PREFIX: &str = "USB:";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn utf16_buf_to_string(buf: &[u8]) -> String {
        let units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end]).trim().to_string()
    }

    /// "VID_20D1&PID_7008" out of a device path, so two identical-looking printers stay apart.
    fn vid_pid(path: &str) -> String {
        let lower = path.to_lowercase();
        match lower.find("vid_") {
            Some(i) => lower[i..].chars().take_while(|c| *c != '#').collect::<String>().to_uppercase(),
            None => String::new(),
        }
    }

    unsafe fn registry_text(set: isize, info: &SpDevinfoData, property: u32) -> String {
        let mut buf = vec![0u8; 512];
        let mut required = 0u32;
        let mut reg_type = 0u32;
        if SetupDiGetDeviceRegistryPropertyW(set, info, property, &mut reg_type, buf.as_mut_ptr(), buf.len() as u32, &mut required) == 0 {
            return String::new();
        }
        utf16_buf_to_string(&buf)
    }

    /// Every USB printer currently plugged in, whether or not Windows has a print queue for it.
    pub fn list() -> Vec<UsbPrinter> {
        let mut found = Vec::new();
        unsafe {
            let set = SetupDiGetClassDevsW(&GUID_USBPRINT, ptr::null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
            if set == INVALID_HANDLE {
                return found;
            }
            let mut index = 0u32;
            loop {
                let mut iface = SpDeviceInterfaceData {
                    cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                    interface_class_guid: GUID_USBPRINT,
                    flags: 0,
                    reserved: 0,
                };
                if SetupDiEnumDeviceInterfaces(set, ptr::null(), &GUID_USBPRINT, index, &mut iface) == 0 {
                    break; // ERROR_NO_MORE_ITEMS: that was the last one
                }
                index += 1;

                let mut required = 0u32;
                SetupDiGetDeviceInterfaceDetailW(set, &iface, ptr::null_mut(), 0, &mut required, ptr::null_mut());
                if required == 0 {
                    continue;
                }
                // u64 backing store: the struct wants 4-byte alignment and this guarantees it.
                let mut detail = vec![0u64; (required as usize + 7) / 8];
                let detail_ptr = detail.as_mut_ptr() as *mut u8;
                // SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize is 8 on 64-bit and 6 on 32-bit.
                *(detail_ptr as *mut u32) = if cfg!(target_pointer_width = "64") { 8 } else { 6 };

                let mut info = SpDevinfoData {
                    cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
                    class_guid: GUID_USBPRINT,
                    dev_inst: 0,
                    reserved: 0,
                };
                if SetupDiGetDeviceInterfaceDetailW(set, &iface, detail_ptr, required, &mut required, &mut info) == 0 {
                    continue;
                }

                let path_bytes = std::slice::from_raw_parts(detail_ptr.add(4), (required as usize).saturating_sub(4));
                let path = utf16_buf_to_string(path_bytes);
                if path.is_empty() {
                    continue;
                }

                let mut description = registry_text(set, &info, SPDRP_FRIENDLYNAME);
                if description.is_empty() {
                    description = registry_text(set, &info, SPDRP_DEVICEDESC);
                }
                if description.is_empty() {
                    description = "Printer USB".to_string();
                }
                let id = vid_pid(&path);
                let name = if id.is_empty() {
                    format!("{} {}", NAME_PREFIX, description)
                } else {
                    format!("{} {} [{}]", NAME_PREFIX, description, id)
                };
                found.push(UsbPrinter { name, description, path });
            }
            SetupDiDestroyDeviceInfoList(set);
        }
        found
    }

    /// Resolves a saved printer name to a plugged-in device. Falls back to the VID/PID in the name,
    /// then to the only device when there is exactly one (the description can change between runs).
    pub fn find(saved_name: &str) -> Option<UsbPrinter> {
        let all = list();
        if let Some(p) = all.iter().find(|p| p.name == saved_name) {
            return Some(p.clone());
        }
        let saved_id = saved_name
            .rsplit('[')
            .next()
            .map(|s| s.trim_end_matches(']').to_string())
            .filter(|s| s.starts_with("VID_"));
        if let Some(id) = saved_id {
            if let Some(p) = all.iter().find(|p| vid_pid(&p.path) == id) {
                return Some(p.clone());
            }
        }
        if all.len() == 1 {
            return all.into_iter().next();
        }
        None
    }

    pub fn write(path: &str, bytes: &[u8]) -> Result<(), String> {
        let w_path = wide(path);
        unsafe {
            let h = CreateFileW(
                w_path.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                0,
            );
            if h == INVALID_HANDLE {
                let e = std::io::Error::last_os_error();
                return Err(format!(
                    "Gagal membuka printer USB (Windows error {}: {}). Pastikan printer menyala dan tidak dipakai aplikasi lain.",
                    e.raw_os_error().unwrap_or(0),
                    e
                ));
            }
            let mut offset = 0usize;
            let mut failure: Option<String> = None;
            while offset < bytes.len() {
                let chunk = &bytes[offset..bytes.len().min(offset + 16 * 1024)];
                let mut written = 0u32;
                if WriteFile(h, chunk.as_ptr(), chunk.len() as u32, &mut written, ptr::null_mut()) == 0 || written == 0 {
                    let e = std::io::Error::last_os_error();
                    failure = Some(format!(
                        "Gagal mengirim data ke printer USB setelah {} dari {} byte (Windows error {}: {})",
                        offset,
                        bytes.len(),
                        e.raw_os_error().unwrap_or(0),
                        e
                    ));
                    break;
                }
                offset += written as usize;
            }
            CloseHandle(h);
            match failure {
                Some(msg) => Err(msg),
                None => Ok(()),
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod winspool {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::Mutex;
    use lazy_static::lazy_static;

    lazy_static! {
        static ref SPOOLER_LOCK: Mutex<()> = Mutex::new(());
    }

    // The Unicode (W) entry points are used throughout: the ANSI ones cannot even open a printer
    // whose name contains a character outside the system code page.
    #[repr(C)]
    struct DocInfoW {
        p_doc_name: *const u16,
        p_output_file: *const u16,
        p_data_type: *const u16,
    }

    /// PRINTER_INFO_2W, the layout `EnumPrintersW` fills in at level 2.
    #[repr(C)]
    struct PrinterInfo2W {
        p_server_name: *const u16,
        p_printer_name: *const u16,
        p_share_name: *const u16,
        p_port_name: *const u16,
        p_driver_name: *const u16,
        p_comment: *const u16,
        p_location: *const u16,
        p_dev_mode: *const c_void,
        p_sep_file: *const u16,
        p_print_processor: *const u16,
        p_datatype: *const u16,
        p_parameters: *const u16,
        p_security_descriptor: *const c_void,
        attributes: u32,
        priority: u32,
        default_priority: u32,
        start_time: u32,
        until_time: u32,
        status: u32,
        c_jobs: u32,
        average_ppm: u32,
    }

    #[link(name = "winspool")]
    extern "system" {
        fn OpenPrinterW(p_printer_name: *const u16, ph_printer: *mut usize, p_default: *const c_void) -> i32;
        fn ClosePrinter(h_printer: usize) -> i32;
        fn StartDocPrinterW(h_printer: usize, level: u32, p_doc_info: *const DocInfoW) -> u32;
        fn EndDocPrinter(h_printer: usize) -> i32;
        fn StartPagePrinter(h_printer: usize) -> i32;
        fn EndPagePrinter(h_printer: usize) -> i32;
        fn WritePrinter(h_printer: usize, p_buf: *const c_void, buf_size: u32, p_written: *mut u32) -> i32;
        fn GetDefaultPrinterW(p_printer_name: *mut u16, pcch_buffer: *mut u32) -> i32;
        fn EnumPrintersW(
            flags: u32,
            name: *const u16,
            level: u32,
            p_printer_enum: *mut u8,
            cb_buf: u32,
            pcb_needed: *mut u32,
            pc_returned: *mut u32,
        ) -> i32;
    }

    #[derive(Debug, Clone)]
    pub struct NativePrinter {
        pub name: String,
        pub driver: String,
        pub port: String,
        pub status: u32,
        pub is_default: bool,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn from_wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }

    /// "(Windows error 5: Access is denied.)" so a failure says WHY, not just that it failed.
    fn os_error() -> String {
        let e = std::io::Error::last_os_error();
        format!("Windows error {}: {}", e.raw_os_error().unwrap_or(0), e)
    }

    pub fn get_default_printer() -> Option<String> {
        let mut size: u32 = 0;
        unsafe {
            GetDefaultPrinterW(ptr::null_mut(), &mut size);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u16; size as usize];
            if GetDefaultPrinterW(buf.as_mut_ptr(), &mut size) != 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                return Some(String::from_utf16_lossy(&buf[..end]));
            }
        }
        None
    }

    /// Lists installed local and connected printers straight from the spooler, with no PowerShell
    /// or PrintManagement module involved, so it also works on locked-down and older Windows.
    pub fn list_printers() -> Result<Vec<NativePrinter>, String> {
        const PRINTER_ENUM_LOCAL: u32 = 0x0000_0002;
        const PRINTER_ENUM_CONNECTIONS: u32 = 0x0000_0004;
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let default_name = get_default_printer();

        unsafe {
            let mut needed: u32 = 0;
            let mut returned: u32 = 0;
            // First call only measures: it "fails" with ERROR_INSUFFICIENT_BUFFER and sets `needed`.
            EnumPrintersW(flags, ptr::null(), 2, ptr::null_mut(), 0, &mut needed, &mut returned);
            if needed == 0 {
                return Ok(Vec::new()); // spooler answered: there are no printers
            }

            // u64 backing store guarantees the 8-byte alignment PRINTER_INFO_2W needs.
            let mut buf = vec![0u64; (needed as usize + 7) / 8];
            if EnumPrintersW(flags, ptr::null(), 2, buf.as_mut_ptr() as *mut u8, needed, &mut needed, &mut returned) == 0 {
                return Err(format!("Gagal membaca daftar printer ({})", os_error()));
            }

            let infos = std::slice::from_raw_parts(buf.as_ptr() as *const PrinterInfo2W, returned as usize);
            Ok(infos
                .iter()
                .map(|i| {
                    let name = from_wide(i.p_printer_name);
                    NativePrinter {
                        is_default: default_name.as_deref() == Some(name.as_str()),
                        name,
                        driver: from_wide(i.p_driver_name),
                        port: from_wide(i.p_port_name),
                        status: i.status,
                    }
                })
                .collect())
        }
    }

    /// Opens and immediately closes a printer without printing anything. Proves the name is valid
    /// and the spooler lets us in.
    #[cfg(test)]
    pub fn can_open_printer(printer_name: &str) -> Result<(), String> {
        let name = wide(printer_name);
        let mut h: usize = 0;
        unsafe {
            if OpenPrinterW(name.as_ptr(), &mut h, ptr::null()) == 0 {
                return Err(format!("Gagal membuka printer '{}' ({})", printer_name, os_error()));
            }
            ClosePrinter(h);
        }
        Ok(())
    }

    pub unsafe fn send_bytes_to_printer(printer_name: &str, bytes: &[u8], doc_title: &str) -> Result<(), String> {
        let _guard = SPOOLER_LOCK.lock().map_err(|e| e.to_string())?;

        // A USB printer picked in settings ("USB: ...") is written to directly: no driver, no queue.
        if printer_name.trim().starts_with(super::usbdirect::NAME_PREFIX) {
            return match super::usbdirect::find(printer_name.trim()) {
                Some(p) => super::usbdirect::write(&p.path, bytes),
                None => Err(format!(
                    "Printer USB '{}' tidak ditemukan. Periksa kabel USB dan pastikan printer menyala.",
                    printer_name.trim()
                )),
            };
        }
        // Nothing chosen yet: a plugged-in USB receipt printer beats the system default, which is
        // usually "Microsoft Print to PDF".
        if printer_name.trim().is_empty() {
            if let Some(p) = super::usbdirect::list().into_iter().next() {
                return super::usbdirect::write(&p.path, bytes);
            }
        }

        let resolved_name = if printer_name.trim().is_empty() {
            get_default_printer().ok_or_else(|| "Tidak ada printer default yang terpasang di sistem".to_string())?
        } else {
            printer_name.to_string()
        };

        let w_printer_name = wide(&resolved_name);
        let w_doc_name = wide(doc_title);
        let w_data_type = wide("RAW");

        let mut h_printer: usize = 0;
        if OpenPrinterW(w_printer_name.as_ptr(), &mut h_printer, ptr::null()) == 0 {
            let why = os_error();
            // The saved queue is gone (driver removed, printer renamed): use a plugged-in USB
            // printer instead of failing.
            if let Some(p) = super::usbdirect::list().into_iter().next() {
                return super::usbdirect::write(&p.path, bytes);
            }
            return Err(format!(
                "Gagal membuka printer '{}' ({}). Periksa nama printer, kabel, dan apakah printer menyala.",
                resolved_name,
                why
            ));
        }

        let doc_info = DocInfoW {
            p_doc_name: w_doc_name.as_ptr(),
            p_output_file: ptr::null(),
            p_data_type: w_data_type.as_ptr(),
        };

        if StartDocPrinterW(h_printer, 1, &doc_info) == 0 {
            let why = os_error();
            ClosePrinter(h_printer);
            return Err(format!("Gagal memulai dokumen printer '{}' ({})", resolved_name, why));
        }

        if StartPagePrinter(h_printer) == 0 {
            let why = os_error();
            EndDocPrinter(h_printer);
            ClosePrinter(h_printer);
            return Err(format!("Gagal memulai halaman printer '{}' ({})", resolved_name, why));
        }

        let mut written: u32 = 0;
        let success = WritePrinter(h_printer, bytes.as_ptr() as *const _, bytes.len() as u32, &mut written);
        let write_error = if success == 0 { Some(os_error()) } else { None };

        EndPagePrinter(h_printer);
        EndDocPrinter(h_printer);
        ClosePrinter(h_printer);

        match write_error {
            Some(why) => Err(format!("Gagal mengirim data ke printer '{}' ({})", resolved_name, why)),
            None if written as usize != bytes.len() => Err(format!(
                "Data terkirim sebagian ke printer '{}' ({} dari {} byte)",
                resolved_name,
                written,
                bytes.len()
            )),
            None => Ok(()),
        }
    }
}

/// Internal helper to resolve printer and send ESC/POS kick pulse
pub async fn kick_cash_drawer_with_pool(
    pool: Option<&sqlx::SqlitePool>,
    printer_name: Option<String>,
) -> Result<String, String> {
    let mut resolved_printer = printer_name.unwrap_or_default();
    if resolved_printer.trim().is_empty() || resolved_printer.starts_with("LAN") || resolved_printer.starts_with("[LAN]") {
        if let Some(p) = pool {
            if let Ok(Some(saved)) = sqlx::query_scalar::<_, String>("SELECT value FROM global_settings WHERE key = 'printer_name'")
                .fetch_optional(p)
                .await
            {
                if !saved.trim().is_empty() {
                    resolved_printer = saved;
                }
            }
        }
    }

    #[cfg(target_os = "android")]
    {
        let _ = resolved_printer;
        Err("Laci kasir lokal tidak tersedia di Android. Hubungkan ke Host Kasir LAN untuk membuka laci kasir jarak jauh.".to_string())
    }

    #[cfg(target_os = "windows")]
    {
        // Standard ESC/POS cash drawer kick pulses:
        // Pin 2 (Drawer 1): ESC p 0 25 250 -> 27, 112, 0, 25, 250
        // Pin 5 (Drawer 2): ESC p 1 25 250 -> 27, 112, 1, 25, 250
        let kick_bytes: [u8; 10] = [
            27, 112, 0, 25, 250,
            27, 112, 1, 25, 250,
        ];
        unsafe {
            winspool::send_bytes_to_printer(&resolved_printer, &kick_bytes, "Cash Drawer Kick")?;
        }
        Ok("Cash drawer kick pulse sent instantly!".to_string())
    }

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        // Linux/macOS fallback
        use std::process::Command;
        let output = Command::new("sh")
            .args([
                "-c",
                &format!(
                    r#"printf '\x1b\x70\x00\x19\xfa\x1b\x70\x01\x19\xfa' > {}"#,
                    resolved_printer
                ),
            ])
            .output()
            .map_err(|e| format!("Failed: {}", e))?;

        if output.status.success() {
            Ok("Cash drawer kick sent!".to_string())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).to_string())
        }
    }
}

/// Send ESC/POS cash drawer kick pulse natively via Windows Spooler C-FFI (Instant <1ms execution)
#[tauri::command]
pub async fn kick_cash_drawer(
    printer_name: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    kick_cash_drawer_with_pool(Some(&state.db_pool), printer_name).await
}

/// Send raw byte array directly to printer via Windows Spooler C-FFI
#[tauri::command]
pub async fn print_raw_receipt(printer_name: String, bytes: Vec<u8>) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (printer_name, bytes);
        Err("Cetak spooler USB lokal tidak didukung langsung di Android. Gunakan LAN Remote Print ke Host Kasir atau cetak sistem.".to_string())
    }

    #[cfg(target_os = "windows")]
    {
        unsafe {
            winspool::send_bytes_to_printer(&printer_name, &bytes, "Kivo POS Receipt")?;
        }
        Ok("Print job sent instantly!".to_string())
    }

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        // Linux/macOS fallback: pipe bytes directly to lp
        use std::process::{Command, Stdio};
        use std::io::Write;
        
        let mut child = Command::new("lp")
            .args(["-d", &printer_name, "-o", "raw"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn lp: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&bytes).map_err(|e| format!("Failed to write to lp stdin: {}", e))?;
        }

        let output = child.wait_with_output().map_err(|e| format!("Failed to wait on lp: {}", e))?;

        if output.status.success() {
            Ok("Print job sent!".to_string())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_printer_json;

    #[test]
    fn no_printers_is_an_empty_list_not_an_error() {
        assert!(parse_printer_json("").unwrap().is_empty());
        assert!(parse_printer_json("  \r\n ").unwrap().is_empty());
    }

    #[test]
    fn a_single_printer_arrives_as_a_bare_object() {
        let raw = r#"{"Name":"TP806","DriverName":"TP806","PortName":"USB002","PrinterStatus":0,"Default":true}"#;
        let printers = parse_printer_json(raw).unwrap();
        assert_eq!(printers.len(), 1);
        assert_eq!(printers[0]["Name"], "TP806");
        assert_eq!(printers[0]["Default"], true);
    }

    #[test]
    fn several_printers_keep_their_default_flag() {
        let raw = r#"[
            {"Name":"TP806","PortName":"USB002","PrinterStatus":0,"Default":true},
            {"Name":"Microsoft Print to PDF","PortName":"PORTPROMPT:","PrinterStatus":0,"Default":false}
        ]"#;
        let printers = parse_printer_json(raw).unwrap();
        let defaults: Vec<&str> = printers
            .iter()
            .filter(|p| p["Default"] == true)
            .map(|p| p["Name"].as_str().unwrap())
            .collect();
        assert_eq!(defaults, vec!["TP806"]);
    }

    #[test]
    fn a_utf8_byte_order_mark_does_not_break_parsing() {
        let raw = "\u{feff}[{\"Name\":\"Kasir \u{e9}\",\"Default\":false}]";
        assert_eq!(parse_printer_json(raw).unwrap()[0]["Name"], "Kasir \u{e9}");
    }

    #[test]
    fn garbage_output_reports_a_readable_error() {
        let err = parse_printer_json("Get-Printer : The spooler service is not running").unwrap_err();
        assert!(err.contains("JSON parse error"));
    }

    #[test]
    fn spooler_status_bits_map_to_the_codes_the_ui_shows() {
        use super::ui_printer_status;
        assert_eq!(ui_printer_status(0), 0); // ready
        assert_eq!(ui_printer_status(0x400), 1); // printing
        assert_eq!(ui_printer_status(0x80), 4); // offline
        assert_eq!(ui_printer_status(0x2), 4); // error
        assert_eq!(ui_printer_status(0x10), 4); // out of paper
        assert_eq!(ui_printer_status(0x1), 8); // paused
        // Offline wins over printing: a dead printer must not look busy.
        assert_eq!(ui_printer_status(0x80 | 0x400), 4);
    }

    /// Runs the real spooler query on the machine running the tests. It asserts only things that
    /// hold on any Windows PC, including one with no printers at all.
    #[cfg(target_os = "windows")]
    #[test]
    fn native_spooler_listing_is_sane() {
        let printers = super::winspool::list_printers().expect("spooler enumeration should not fail");
        assert!(printers.iter().all(|p| !p.name.is_empty()), "every printer has a name");
        assert!(printers.iter().filter(|p| p.is_default).count() <= 1, "at most one default");
        if let Some(default) = super::winspool::get_default_printer() {
            assert!(
                printers.iter().any(|p| p.name == default && p.is_default),
                "the Windows default printer must be listed and flagged"
            );
        }
    }

    /// Diagnostic, not part of the normal run:
    /// `cargo test --lib native_printer_report -- --ignored --nocapture`
    /// Lists printers and opens/closes each one. It never prints and never pulses the drawer.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore]
    fn native_printer_report() {
        for p in super::winspool::list_printers().expect("enumeration") {
            let open = super::winspool::can_open_printer(&p.name);
            println!(
                "{:<28} port={:<12} driver={:<22} status={} default={} open={}",
                p.name,
                p.port,
                p.driver,
                super::ui_printer_status(p.status),
                p.is_default,
                match open {
                    Ok(()) => "ok".to_string(),
                    Err(e) => e,
                }
            );
        }
    }
}
