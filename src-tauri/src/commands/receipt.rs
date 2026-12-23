//! Thermal receipt ESC/POS formatting and reprinting from backend commands and Kivo AI.

use crate::db::models::sales::SaleDetail;
use crate::AppState;
use std::collections::HashMap;
use tauri::State;

pub struct ReceiptSettings {
    pub printer_name: String,
    pub width: usize,
    pub header: String,
    pub address: String,
    pub footer: String,
    pub autocut: bool,
}

impl ReceiptSettings {
    pub fn from_map(map: &HashMap<String, String>) -> Self {
        let p_width = map.get("printer_width").map(String::as_str).unwrap_or("80mm");
        let mut width = if p_width == "58mm" { 32 } else { 48 };
        if let Some(chars) = map.get("printer_chars_per_line").and_then(|s| s.trim().parse::<usize>().ok()) {
            if chars >= 16 {
                width = chars;
            }
        }
        Self {
            printer_name: map.get("printer_name").cloned().unwrap_or_default(),
            width,
            header: map
                .get("receipt_header")
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| "KIVO ERP".to_string()),
            address: map.get("receipt_address").cloned().unwrap_or_default(),
            footer: map
                .get("receipt_footer")
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| "Terima kasih atas kunjungan Anda!".to_string()),
            autocut: map.get("printer_autocut").map(String::as_str) != Some("false"),
        }
    }
}

pub(crate) async fn load_receipt_settings(pool: &sqlx::SqlitePool) -> ReceiptSettings {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM global_settings WHERE key IN (
            'printer_name', 'printer_width', 'printer_chars_per_line',
            'receipt_header', 'receipt_address', 'receipt_footer', 'printer_autocut'
        )",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let map: HashMap<String, String> = rows.into_iter().collect();
    ReceiptSettings::from_map(&map)
}

fn format_idr(amount: f64) -> String {
    let rounded = amount.round() as i64;
    let negative = rounded < 0;
    let digits = rounded.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if negative { format!("-{}", formatted) } else { formatted }
}

fn format_qty(qty: f64) -> String {
    if (qty - qty.round()).abs() < 1e-6 {
        format!("{}", qty.round() as i64)
    } else {
        let s = format!("{:.3}", qty);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct EscPos {
    bytes: Vec<u8>,
}

impl EscPos {
    fn new() -> Self {
        let mut s = Self { bytes: Vec::with_capacity(1024) };
        s.bytes.extend_from_slice(&[0x1b, 0x40]); // ESC @ init
        s
    }

    fn kick_drawer(&mut self) -> &mut Self {
        self.bytes.extend_from_slice(&[0x1b, 0x70, 0, 25, 250]);
        self
    }

    fn align_left(&mut self) -> &mut Self {
        self.bytes.extend_from_slice(&[0x1b, 0x61, 0]);
        self
    }

    fn bold(&mut self, on: bool) -> &mut Self {
        self.bytes.extend_from_slice(&[0x1b, 0x45, if on { 1 } else { 0 }]);
        self
    }

    fn text(&mut self, s: &str) -> &mut Self {
        for ch in s.chars() {
            let code = ch as u32;
            self.bytes.push(if code <= 255 { code as u8 } else { b'?' });
        }
        self
    }

    fn line(&mut self, s: &str) -> &mut Self {
        self.text(s);
        self.bytes.push(b'\n');
        self
    }

    fn draw_line(&mut self, width: usize) -> &mut Self {
        self.line(&"-".repeat(width))
    }

    fn left_right(&mut self, left: &str, right: &str, width: usize) -> &mut Self {
        let l_len = left.chars().count();
        let r_len = right.chars().count();
        if l_len + r_len <= width {
            let spaces = width - l_len - r_len;
            self.line(&format!("{}{}{}", left, " ".repeat(spaces), right))
        } else {
            let max_left = width.saturating_sub(r_len + 1).max(1);
            let trunc: String = left.chars().take(max_left).collect();
            let spaces = width.saturating_sub(trunc.chars().count() + r_len);
            self.line(&format!("{}{}{}", trunc, " ".repeat(spaces), right))
        }
    }

    fn feed(&mut self, lines: u8) -> &mut Self {
        self.bytes.extend_from_slice(&[0x1b, 0x64, lines]);
        self
    }

    fn cut(&mut self) -> &mut Self {
        self.bytes.extend_from_slice(&[0x1d, 0x56, 0x42, 0x00]);
        self
    }
}

pub fn build_escpos_receipt(data: &SaleDetail, cfg: &ReceiptSettings, open_drawer: bool) -> Vec<u8> {
    let width = cfg.width;
    let mut b = EscPos::new();
    if open_drawer {
        b.kick_drawer();
    }
    b.align_left();
    b.bold(true).line(&cfg.header).bold(false);
    if !cfg.address.trim().is_empty() {
        for addr_line in cfg.address.lines() {
            b.line(addr_line);
        }
    }
    b.feed(1);

    let date_str: String = if data.sale.created_at.is_empty() {
        "-".to_string()
    } else {
        data.sale.created_at.replace('T', " ").chars().take(19).collect()
    };
    let no_label = format!("No: {}", data.sale.transaction_no);
    if no_label.chars().count() + 1 + date_str.chars().count() <= width {
        b.left_right(&no_label, &date_str, width);
    } else {
        b.line(&no_label);
        b.line(&format!("Tgl: {}", date_str));
    }

    let cashier = data.cashier_name.as_deref().unwrap_or("Kasir");
    let price_type = if data.sale.price_type == "wholesale" { "Grosir" } else { "Eceran" };
    let cashier_label = format!("Kasir: {}", cashier);
    let type_label = format!("Tipe: {}", price_type);
    if cashier_label.chars().count() + 1 + type_label.chars().count() <= width {
        b.left_right(&cashier_label, &type_label, width);
    } else {
        b.line(&cashier_label);
        b.line(&type_label);
    }
    b.feed(1);

    b.draw_line(width);
    for line in &data.lines {
        let name = line.item_name.as_deref().unwrap_or("Produk");
        b.bold(true).line(name).bold(false);

        let unit = line.unit_name.as_deref().unwrap_or("Pcs");
        let subtotal = if line.subtotal != 0.0 {
            line.subtotal
        } else {
            line.qty * line.price - line.discount_amount
        };
        b.left_right(
            &format!("  {} {} x {}", format_qty(line.qty), unit, format_idr(line.price)),
            &format_idr(subtotal),
            width,
        );
        if line.discount_amount > 0.0 {
            b.left_right("  (Diskon Item)", &format!("-{}", format_idr(line.discount_amount)), width);
        }
    }
    b.draw_line(width);

    b.left_right("Subtotal:", &format!("Rp {}", format_idr(data.sale.total_amount)), width);
    if data.sale.discount_amount > 0.0 {
        b.left_right("Diskon Total:", &format!("-Rp {}", format_idr(data.sale.discount_amount)), width);
    }
    if data.sale.tax_amount > 0.0 {
        b.left_right("Pajak:", &format!("Rp {}", format_idr(data.sale.tax_amount)), width);
    }

    let grand_total = data.sale.grand_total.round();
    b.bold(true);
    b.left_right("TOTAL:", &format!("Rp {}", format_idr(grand_total)), width);
    b.bold(false);
    b.draw_line(width);

    if !data.payments.is_empty() {
        let mut total_paid = 0.0;
        for p in &data.payments {
            total_paid += p.amount;
            let label = if p.method.trim().is_empty() {
                "TUNAI".to_string()
            } else {
                p.method.to_uppercase()
            };
            b.left_right(&format!("{}:", label), &format!("Rp {}", format_idr(p.amount)), width);
        }
        if total_paid > grand_total {
            b.bold(true);
            b.left_right("KEMBALI:", &format!("Rp {}", format_idr(total_paid - grand_total)), width);
            b.bold(false);
        }
    } else {
        b.left_right("BAYAR (TUNAI):", &format!("Rp {}", format_idr(grand_total)), width);
    }
    b.draw_line(width);

    b.feed(1);
    if !cfg.footer.trim().is_empty() {
        b.line(&cfg.footer);
    }
    b.line("Kivo POS & Business Platform");
    b.feed(5);
    if cfg.autocut {
        b.cut();
    }
    b.bytes
}

pub(crate) async fn reprint_receipt_pool(
    pool: &sqlx::SqlitePool,
    sale_id: Option<&str>,
    transaction_no: Option<&str>,
    printer_override: Option<&str>,
    open_drawer: bool,
) -> Result<serde_json::Value, String> {
    let resolved_id = crate::commands::sales::resolve_sale_id(pool, sale_id, transaction_no).await?;
    let detail = crate::commands::sales::get_sale_detail_pool(pool, &resolved_id).await?;
    let settings = load_receipt_settings(pool).await;
    let printer = printer_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| settings.printer_name.clone());

    let bytes = build_escpos_receipt(&detail, &settings, open_drawer);
    crate::commands::maintenance::print_raw_receipt(printer.clone(), bytes).await?;

    Ok(serde_json::json!({
        "printed": true,
        "sale_id": detail.sale.id,
        "transaction_no": detail.sale.transaction_no,
        "printer": if printer.is_empty() { "default" } else { printer.as_str() },
        "grand_total": detail.sale.grand_total,
        "item_count": detail.lines.len()
    }))
}

#[tauri::command]
pub async fn reprint_receipt(
    sale_id: Option<String>,
    transaction_no: Option<String>,
    printer_name: Option<String>,
    open_drawer: Option<bool>,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    reprint_receipt_pool(
        &state.db_pool,
        sale_id.as_deref(),
        transaction_no.as_deref(),
        printer_name.as_deref(),
        open_drawer.unwrap_or(false),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::sales::{Sale, SaleLine, SalePayment};

    fn sample_detail() -> SaleDetail {
        SaleDetail {
            sale: Sale {
                id: "s1".into(),
                transaction_no: "1505/KSR/2612".into(),
                branch_id: "branch_001".into(),
                customer_id: None,
                user_id: Some("u1".into()),
                total_amount: 60000.0,
                discount_amount: 0.0,
                tax_amount: 0.0,
                grand_total: 60000.0,
                status: "completed".into(),
                price_type: "retail".into(),
                notes: None,
                created_at: "2026-12-17 10:00:00".into(),
                total_cogs: Some(42000.0),
            },
            lines: vec![SaleLine {
                id: "l1".into(),
                sale_id: "s1".into(),
                item_id: "i1".into(),
                unit_id: "u1".into(),
                qty: 2.0,
                price_type: "retail".into(),
                price: 30000.0,
                discount_amount: 0.0,
                subtotal: 60000.0,
                hpp_value: 21000.0,
                notes: None,
                item_name: Some("PARACETAMOL 500MG".into()),
                unit_name: Some("Box".into()),
            }],
            payments: vec![SalePayment {
                id: "p1".into(),
                sale_id: "s1".into(),
                amount: 100000.0,
                method: "cash".into(),
                reference: None,
                created_at: "2026-12-17 10:00:00".into(),
            }],
            cashier_name: Some("Budi".into()),
        }
    }

    #[test]
    fn formats_idr_and_builds_complete_escpos_receipt() {
        assert_eq!(format_idr(60000.0), "60.000");
        assert_eq!(format_idr(1250000.0), "1.250.000");
        assert_eq!(format_qty(2.0), "2");
        assert_eq!(format_qty(1.5), "1.5");

        let mut map = HashMap::new();
        map.insert("receipt_header".into(), "APOTEK TERANG".into());
        map.insert("printer_width".into(), "58mm".into());
        let cfg = ReceiptSettings::from_map(&map);
        assert_eq!(cfg.width, 32);

        let bytes = build_escpos_receipt(&sample_detail(), &cfg, false);
        assert_eq!(&bytes[..2], &[0x1b, 0x40], "starts with ESC @");
        assert!(!bytes.windows(5).any(|w| w == [0x1b, 0x70, 0, 25, 250]), "reprint does not kick drawer by default");
        assert!(bytes.ends_with(&[0x1d, 0x56, 0x42, 0x00]), "ends with autocut");

        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("APOTEK TERANG"));
        assert!(text.contains("1505/KSR/2612"));
        assert!(text.contains("PARACETAMOL 500MG"));
        assert!(text.contains("2 Box x 30.000"));
        assert!(text.contains("Rp 60.000"));
        assert!(text.contains("KEMBALI:"));
        assert!(text.contains("Rp 40.000"));

        let with_drawer = build_escpos_receipt(&sample_detail(), &cfg, true);
        assert!(with_drawer.windows(5).any(|w| w == [0x1b, 0x70, 0, 25, 250]));
    }
}
