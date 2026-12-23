//! Approval for changes the built-in AI wants to make.
//!
//! Every run of Kivo AI gets its own MCP token. A call to a tool that changes data with that token
//! is held until the user answers in the chat window. The point is to ask as little as possible:
//!
//! * a bulk tool (many items in one call) is **one** question that shows how many rows and a sample;
//! * previews (`dry_run`) change nothing and are never asked about;
//! * questions that arrive together are shown as one card and answered with one click;
//! * "approve" can be remembered for the same tool, or for everything, until that reply ends;
//! * deleting and cancelling is never remembered: it is asked each time.
//!
//! Callers that use the user's own full token (external MCP clients) are not affected.

use lazy_static::lazy_static;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Runtime};
use tokio::sync::oneshot;
use uuid::Uuid;

pub const EVENT: &str = "kivo:approval";
const WAIT: Duration = Duration::from_secs(10 * 60);
const SAMPLE_ROWS: usize = 8;

struct Run {
    session_id: String,
    approve_all: bool,
    tools: HashSet<String>,
    /// Attachments the assistant has not managed to read yet.
    unread: Vec<String>,
    /// The user of this run holds `sales.delete`.
    delete_sales: bool,
    /// Which assistant and which user, for reports filed during the run.
    provider: String,
    user: String,
}

struct Slot {
    view: ApprovalView,
    token: String,
    tx: Option<oneshot::Sender<bool>>,
}

lazy_static! {
    static ref RUNS: Mutex<HashMap<String, Run>> = Mutex::new(HashMap::new());
    static ref PENDING: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
}

/// What the window shows for one waiting change.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    pub id: String,
    pub session_id: String,
    pub tool: String,
    pub title: String,
    /// Rows or records this one call touches.
    pub count: usize,
    /// A few of them, one short line each.
    pub lines: Vec<String>,
    /// How many more there are than `lines` shows.
    pub more: usize,
    /// Deleting or cancelling: never remembered.
    pub destructive: bool,
}

// ─── runs ─────────────────────────────────────────────────────────────────────

/// A token that lets one run of the assistant change data once the user agrees.
pub fn mint(session_id: &str) -> String {
    let token = format!("kivo_ag_{}", Uuid::new_v4().simple());
    if let Ok(mut runs) = RUNS.lock() {
        runs.insert(token.clone(), Run { session_id: session_id.into(), approve_all: false, tools: HashSet::new(), unread: Vec::new(), delete_sales: false, provider: String::new(), user: String::new() });
    }
    token
}

/// Off until granted: whoever starts a run has to check the user's own permission.
pub fn allow_sale_delete(token: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        if let Some(run) = runs.get_mut(token) {
            run.delete_sales = true;
        }
    }
}

pub fn label(token: &str, provider: &str, user: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        if let Some(run) = runs.get_mut(token) {
            run.provider = provider.into();
            run.user = user.into();
        }
    }
}

/// The assistant and user behind a run's token; empty for any other token.
pub fn who(token: &str) -> (String, String) {
    RUNS.lock()
        .ok()
        .and_then(|r| r.get(token).map(|run| (run.provider.clone(), run.user.clone())))
        .unwrap_or_default()
}

pub fn may_delete_sales(token: &str) -> bool {
    RUNS.lock().map(|r| r.get(token).is_some_and(|run| run.delete_sales)).unwrap_or(false)
}

/// While any attachment is unread nothing may be changed, so no record is made from guessed contents.
pub fn hold(token: &str, unread: &[String]) {
    if let Ok(mut runs) = RUNS.lock() {
        if let Some(run) = runs.get_mut(token) {
            run.unread = unread.to_vec();
        }
    }
}

/// The run ended: its token stops working, what was remembered is forgotten, and anything still
/// waiting is turned down.
pub fn release<R: Runtime>(app: &AppHandle<R>, token: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.remove(token);
    }
    drop_pending(app, |s| s.token == token);
}

/// The user pressed stop: nothing of this chat may stay waiting.
pub fn cancel_session<R: Runtime>(app: &AppHandle<R>, session_id: &str) {
    drop_pending(app, |s| s.view.session_id == session_id);
}

pub fn is_agent_token(token: &str) -> bool {
    RUNS.lock().map(|r| r.contains_key(token)).unwrap_or(false)
}

fn drop_pending<R: Runtime>(app: &AppHandle<R>, matches: impl Fn(&Slot) -> bool) {
    let mut gone = Vec::new();
    if let Ok(mut pending) = PENDING.lock() {
        let mut i = 0;
        while i < pending.len() {
            if matches(&pending[i]) {
                gone.push(pending.remove(i));
            } else {
                i += 1;
            }
        }
    }
    if gone.is_empty() {
        return;
    }
    for mut slot in gone {
        if let Some(tx) = slot.tx.take() {
            let _ = tx.send(false);
        }
    }
    broadcast(app);
}

fn broadcast<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit(EVENT, list());
}

pub fn list() -> Vec<ApprovalView> {
    PENDING.lock().map(|p| p.iter().map(|s| s.view.clone()).collect()).unwrap_or_default()
}

// ─── deciding whether to ask ──────────────────────────────────────────────────

pub fn is_destructive(tool: &str) -> bool {
    tool.starts_with("delete_") || tool.starts_with("cancel_") || tool.starts_with("remove_")
}

/// The only tool that honours `dry_run`. Every other one ignores it and saves.
const PREVIEWS: &str = "bulk_update_items";

fn asks_dry_run(args: &Value) -> Option<bool> {
    match args.get("dry_run")? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        _ => None,
    }
}

/// A preview changes nothing, so it needs no approval. `bulk_update_items` previews by default
/// when it is a formula (`adjust`) and applies by default when it is a list of `updates`.
pub fn is_preview(tool: &str, args: &Value) -> bool {
    let given = |key: &str| args.get(key).is_some_and(|v| !v.is_null());
    tool == PREVIEWS && asks_dry_run(args).unwrap_or_else(|| given("adjust") && !given("updates"))
}

/// A change asked for as a preview by a tool that has none: running it would save for real.
pub fn cannot_preview(tool: &str, args: &Value) -> bool {
    tool != PREVIEWS && asks_dry_run(args) == Some(true)
}

fn granted(token: &str, tool: &str) -> bool {
    RUNS.lock()
        .ok()
        .and_then(|r| r.get(token).map(|run| run.approve_all || run.tools.contains(tool)))
        .unwrap_or(false)
}

/// Waits for the user. `Ok(())` means go ahead; `Err` is the message the assistant gets back.
pub async fn ask<R: Runtime>(app: &AppHandle<R>, pool: &SqlitePool, token: &str, tool: &str, args: &Value) -> Result<(), String> {
    let unread = RUNS.lock().ok().and_then(|r| r.get(token).map(|run| run.unread.join(", "))).unwrap_or_default();
    if !unread.is_empty() {
        return Err(format!(
            "Lampiran belum terbaca ({unread}), jadi tidak ada yang diubah. Buka dulu file itu. Kalau tidak bisa, beri tahu pengguna dan minta file dikirim ulang atau isinya ditempel; jangan menebak."
        ));
    }
    let destructive = is_destructive(tool);
    if !destructive && granted(token, tool) {
        return Ok(());
    }
    let session_id = RUNS
        .lock()
        .ok()
        .and_then(|r| r.get(token).map(|run| run.session_id.clone()))
        .ok_or("Sesi AI sudah berakhir")?;

    let summary = describe(pool, tool, args).await;
    let (tx, rx) = oneshot::channel();
    let id = Uuid::new_v4().to_string();
    let view = ApprovalView {
        id: id.clone(),
        session_id,
        tool: tool.into(),
        title: summary.title,
        count: summary.count,
        lines: summary.lines,
        more: summary.more,
        destructive,
    };
    if let Ok(mut pending) = PENDING.lock() {
        pending.push(Slot { view, token: token.into(), tx: Some(tx) });
    }
    broadcast(app);

    // If the caller goes away (the run was stopped), the entry must not stay on screen.
    struct Cleanup<'a, R: Runtime>(&'a AppHandle<R>, String);
    impl<R: Runtime> Drop for Cleanup<'_, R> {
        fn drop(&mut self) {
            let id = self.1.clone();
            drop_pending(self.0, |s| s.view.id == id);
        }
    }
    let _cleanup = Cleanup(app, id);

    match tokio::time::timeout(WAIT, rx).await {
        Ok(Ok(true)) => Ok(()),
        Ok(_) => Err(format!("{REJECTED}. Jangan ulangi perubahan ini; tanyakan apa yang ingin diubah.")),
        Err(_) => Err(format!("{UNANSWERED} dalam 10 menit, jadi perubahan dibatalkan.")),
    }
}

const REJECTED: &str = "Ditolak oleh pengguna";
const UNANSWERED: &str = "Persetujuan tidak dijawab";

/// Whether a tool's error text says the change was refused, not that something broke.
/// The CLIs pass the text on in different places, so the whole error is searched.
pub fn refused(error: &serde_json::Value) -> bool {
    let text = error.to_string();
    text.contains(REJECTED) || text.contains(UNANSWERED)
}

/// How far an approval reaches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    /// Only these changes.
    Once,
    /// These, and later changes made by the same tools in this reply.
    Tool,
    /// Everything except deleting and cancelling, until this reply ends.
    All,
}

impl Scope {
    pub fn parse(s: &str) -> Scope {
        match s {
            "tool" => Scope::Tool,
            "all" => Scope::All,
            _ => Scope::Once,
        }
    }
}

/// Answers waiting changes. Returns how many were answered. Changes of the same run that the new
/// grant covers are let through too, so one click clears the whole card.
pub fn resolve<R: Runtime>(app: &AppHandle<R>, ids: &[String], approve: bool, scope: Scope) -> usize {
    let mut answered: Vec<(Option<oneshot::Sender<bool>>, bool)> = Vec::new();
    if let Ok(mut pending) = PENDING.lock() {
        let mut chosen: Vec<(String, String)> = Vec::new(); // (token, tool)
        let mut i = 0;
        while i < pending.len() {
            if ids.contains(&pending[i].view.id) {
                let mut slot = pending.remove(i);
                chosen.push((slot.token.clone(), slot.view.tool.clone()));
                answered.push((slot.tx.take(), approve));
            } else {
                i += 1;
            }
        }
        if approve && scope != Scope::Once {
            if let Ok(mut runs) = RUNS.lock() {
                for (token, tool) in &chosen {
                    if let Some(run) = runs.get_mut(token) {
                        match scope {
                            Scope::All => run.approve_all = true,
                            _ if !is_destructive(tool) => {
                                run.tools.insert(tool.clone());
                            }
                            _ => {}
                        }
                    }
                }
                // Anything already waiting that the grant now covers.
                let mut i = 0;
                while i < pending.len() {
                    let covered = !pending[i].view.destructive
                        && runs
                            .get(&pending[i].token)
                            .is_some_and(|run| run.approve_all || run.tools.contains(&pending[i].view.tool));
                    if covered {
                        let mut slot = pending.remove(i);
                        answered.push((slot.tx.take(), true));
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }
    let n = answered.len();
    for (tx, ok) in answered {
        if let Some(tx) = tx {
            let _ = tx.send(ok);
        }
    }
    broadcast(app);
    n
}

// ─── what the question says ───────────────────────────────────────────────────

struct Summary {
    title: String,
    count: usize,
    lines: Vec<String>,
    more: usize,
}

fn tool_title(tool: &str) -> String {
    match tool {
        "add_item" => "Tambah 1 barang".into(),
        "bulk_add_items" => "Tambah barang".into(),
        "update_item" => "Ubah 1 barang".into(),
        "bulk_update_items" => "Ubah barang".into(),
        "delete_item" => "Hapus barang".into(),
        "adjust_stock" => "Sesuaikan stok".into(),
        "bulk_stock_opname" => "Stok opname".into(),
        "add_category" => "Tambah kategori".into(),
        "update_category" => "Ubah kategori".into(),
        "delete_category" => "Hapus kategori".into(),
        "add_brand" => "Tambah merek".into(),
        "update_brand" => "Ubah merek".into(),
        "delete_brand" => "Hapus merek".into(),
        "add_supplier" => "Tambah supplier".into(),
        "update_supplier" => "Ubah supplier".into(),
        "toggle_supplier_active" => "Aktifkan/nonaktifkan supplier".into(),
        "add_customer" => "Tambah pelanggan".into(),
        "update_customer" => "Ubah pelanggan".into(),
        "toggle_customer_active" => "Aktifkan/nonaktifkan pelanggan".into(),
        "create_purchase_order" => "Buat pesanan pembelian".into(),
        "cancel_purchase_order" => "Batalkan pesanan pembelian".into(),
        "receive_goods_direct" => "Terima barang langsung".into(),
        "create_sale" => "Catat penjualan".into(),
        "delete_sale" => "Hapus transaksi penjualan".into(),
        "reprint_receipt" => "Cetak ulang struk".into(),
        "correct_sale_hpp" => "Koreksi HPP transaksi".into(),
        "create_promo" => "Buat promo".into(),
        "toggle_promo_active" => "Aktifkan/nonaktifkan promo".into(),
        "delete_promo" => "Hapus promo".into(),
        "create_account" | "update_account" => "Ubah akun keuangan".into(),
        "create_manual_journal" => "Catat jurnal manual".into(),
        "record_cash_in" => "Catat kas masuk".into(),
        "record_cash_out" => "Catat kas keluar".into(),
        "save_health_record" => "Simpan rekam kesehatan".into(),
        other => format!("Jalankan {}", other),
    }
}

/// The list inside the arguments that this call works through, if it is a bulk call.
fn rows_of<'a>(tool: &str, args: &'a Value) -> Option<&'a Vec<Value>> {
    let keys: &[&str] = match tool {
        "bulk_update_items" => &["updates"],
        "bulk_add_items" | "bulk_stock_opname" => &["items"],
        "receive_goods_direct" | "create_purchase_order" => &["items", "lines"],
        "create_manual_journal" => &["lines", "entries"],
        _ => &["items", "updates", "lines"],
    };
    keys.iter().find_map(|k| args.get(*k).and_then(|v| v.as_array()))
}

fn short(text: &str, max: usize) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        t
    } else {
        format!("{}…", t.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

fn plain(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(short(s, 40)),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "ya".into() } else { "tidak".into() }),
        _ => None,
    }
}

const NAME_KEYS: [&str; 6] = ["name", "item_name", "sku", "barcode", "item", "title"];
const ID_KEYS: [&str; 2] = ["item_id", "id"];
const HIDDEN_KEYS: [&str; 6] = ["branch_id", "dry_run", "notes", "unit_id", "category_id", "brand_id"];

async fn item_name(pool: &SqlitePool, id: &str) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT name FROM items WHERE id = ?").bind(id).fetch_optional(pool).await.ok().flatten()
}

/// `Paracetamol: price 5000, qty 10` for one object.
async fn line_of(pool: &SqlitePool, entry: &Value) -> String {
    let Some(obj) = entry.as_object() else {
        return plain(entry).unwrap_or_default();
    };
    let mut label = NAME_KEYS.iter().find_map(|k| obj.get(*k).and_then(plain));
    if label.is_none() {
        for k in ID_KEYS {
            if let Some(id) = obj.get(k).and_then(|v| v.as_str()) {
                label = Some(item_name(pool, id).await.unwrap_or_else(|| short(id, 24)));
                break;
            }
        }
    }
    let mut details: Vec<String> = Vec::new();
    for (k, v) in obj {
        if NAME_KEYS.contains(&k.as_str()) && label.is_some() && obj.get(k).and_then(plain) == label {
            continue;
        }
        if ID_KEYS.contains(&k.as_str()) || HIDDEN_KEYS.contains(&k.as_str()) {
            continue;
        }
        if let Some(text) = plain(v) {
            details.push(format!("{} {}", k, text));
        }
        if details.len() >= 4 {
            break;
        }
    }
    match (label, details.is_empty()) {
        (Some(l), true) => l,
        (Some(l), false) => format!("{}: {}", l, details.join(", ")),
        (None, _) => details.join(", "),
    }
}

async fn describe(pool: &SqlitePool, tool: &str, args: &Value) -> Summary {
    let base = tool_title(tool);
    if let Some(rows) = rows_of(tool, args) {
        let mut lines = Vec::new();
        for row in rows.iter().take(SAMPLE_ROWS) {
            lines.push(line_of(pool, row).await);
        }
        return Summary {
            title: format!("{} ({} baris)", base, rows.len()),
            count: rows.len(),
            more: rows.len().saturating_sub(lines.len()),
            lines,
        };
    }
    // A price formula over many items.
    if tool == "bulk_update_items" {
        if let Some(adjust) = args.get("adjust") {
            let line = short(&adjust.to_string(), 160);
            return Summary { title: "Ubah harga/stok massal dengan rumus".into(), count: 1, lines: vec![line], more: 0 };
        }
    }
    // The receipt number and total, so the user knows which sale is about to disappear.
    if tool == "delete_sale" {
        let id = args.get("sale_id").and_then(|v| v.as_str()).unwrap_or_default();
        let found: Option<(String, f64, String)> =
            sqlx::query_as("SELECT transaction_no, grand_total, datetime(created_at, 'localtime') FROM sales WHERE id = ?")
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
        let line = match found {
            Some((no, total, at)) => format!("{no}: total Rp {total:.0}, {at}"),
            None => short(id, 40),
        };
        return Summary { title: base, count: 1, lines: vec![line], more: 0 };
    }
    let lines = if args.is_object() { vec![line_of(pool, args).await] } else { Vec::new() };
    let lines = lines.into_iter().filter(|l| !l.is_empty()).collect();
    Summary { title: base, count: 1, lines, more: 0 }
}

#[tauri::command]
pub fn agent_approvals() -> Vec<ApprovalView> {
    list()
}

/// `scope` is `once`, `tool` or `all`; it only matters when approving.
#[tauri::command]
pub fn agent_approval_resolve(app: AppHandle, ids: Vec<String>, approve: bool, scope: String) -> usize {
    resolve(&app, &ids, approve, Scope::parse(&scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_need_no_approval() {
        assert!(is_preview("bulk_update_items", &json!({ "dry_run": true, "updates": [] })));
        assert!(is_preview("bulk_update_items", &json!({ "adjust": {} })));
        assert!(!is_preview("bulk_update_items", &json!({ "adjust": {}, "dry_run": false })));
        assert!(!is_preview("bulk_update_items", &json!({ "updates": [{}] })));
        assert!(!is_preview("update_item", &json!({})));
    }

    #[test]
    fn dry_run_does_not_skip_approval_on_a_tool_that_would_save_anyway() {
        for tool in ["receive_goods_direct", "delete_item", "create_sale"] {
            assert!(!is_preview(tool, &json!({ "dry_run": true })), "{tool}");
            assert!(cannot_preview(tool, &json!({ "dry_run": true })), "{tool}");
            assert!(!cannot_preview(tool, &json!({ "dry_run": false })), "{tool}");
        }
        assert!(!cannot_preview("bulk_update_items", &json!({ "dry_run": true })));
    }

    #[test]
    fn deleting_is_never_remembered() {
        assert!(is_destructive("delete_item"));
        assert!(is_destructive("cancel_purchase_order"));
        assert!(!is_destructive("bulk_add_items"));
    }

    #[test]
    fn bulk_calls_are_one_question_with_a_sample() {
        let rows: Vec<Value> = (0..30).map(|i| json!({ "name": format!("Barang {}", i), "price": 1000 + i })).collect();
        assert_eq!(rows_of("bulk_add_items", &json!({ "items": rows })).map(|r| r.len()), Some(30));
    }

    #[test]
    fn short_text_is_cut() {
        assert_eq!(short("a  b", 10), "a b");
        assert_eq!(short(&"x".repeat(50), 10).chars().count(), 10);
    }

    #[test]
    fn scope_words() {
        assert_eq!(Scope::parse("tool"), Scope::Tool);
        assert_eq!(Scope::parse("all"), Scope::All);
        assert_eq!(Scope::parse("whatever"), Scope::Once);
    }

    #[tokio::test]
    async fn nothing_is_changed_while_an_attachment_is_unread() {
        let app = tauri::test::mock_app();
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let token = mint("chat-unread");
        hold(&token, &["ab12-faktur.pdf".into()]);
        let refused_with = ask(app.handle(), &pool, &token, "receive_goods", &json!({})).await.unwrap_err();
        assert!(refused_with.contains("ab12-faktur.pdf") && refused_with.contains("tidak ada yang diubah"), "{refused_with}");
        assert!(list().iter().all(|v| v.session_id != "chat-unread"), "the user must not even be asked");
    }

    #[tokio::test]
    async fn one_answer_covers_the_rest_of_the_reply_but_never_deleting() {
        let app = tauri::test::mock_app();
        let handle = app.handle().clone();
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let token = mint("chat-1");
        let bulk = json!({ "items": (0..40).map(|i| json!({ "name": format!("Barang {}", i), "price": 1000 })).collect::<Vec<_>>() });

        // A 40-row bulk call is one waiting question with a short sample.
        let (h, p, t, a) = (handle.clone(), pool.clone(), token.clone(), bulk.clone());
        let first = tokio::spawn(async move { ask(&h, &p, &t, "bulk_add_items", &a).await });
        let waiting = loop {
            let now: Vec<_> = list().into_iter().filter(|v| v.session_id == "chat-1").collect();
            if !now.is_empty() {
                break now;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert_eq!(waiting.len(), 1);
        assert_eq!((waiting[0].count, waiting[0].lines.len(), waiting[0].more), (40, SAMPLE_ROWS, 40 - SAMPLE_ROWS));

        // Same tool asked again while waiting: both are answered by one click.
        let (h, p, t, a) = (handle.clone(), pool.clone(), token.clone(), bulk.clone());
        let second = tokio::spawn(async move { ask(&h, &p, &t, "bulk_add_items", &a).await });
        while list().iter().filter(|v| v.session_id == "chat-1").count() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let ids: Vec<String> = list().into_iter().filter(|v| v.session_id == "chat-1").map(|v| v.id).collect();
        assert_eq!(resolve(&handle, &ids[..1], true, Scope::Tool), 2);
        assert!(first.await.unwrap().is_ok() && second.await.unwrap().is_ok());

        // Later calls of that tool go straight through...
        assert!(ask(&handle, &pool, &token, "bulk_add_items", &bulk).await.is_ok());
        // ...but deleting is asked every time, and a "no" comes back as an error.
        let (h, p, t) = (handle.clone(), pool.clone(), token.clone());
        let del = tokio::spawn(async move { ask(&h, &p, &t, "delete_item", &json!({ "item_id": "x" })).await });
        let id = loop {
            if let Some(v) = list().into_iter().find(|v| v.session_id == "chat-1") {
                break v.id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        resolve(&handle, &[id], true, Scope::All);
        assert!(del.await.unwrap().is_ok());
        let (h, p, t) = (handle.clone(), pool.clone(), token.clone());
        let again = tokio::spawn(async move { ask(&h, &p, &t, "delete_item", &json!({ "item_id": "y" })).await });
        let id = loop {
            if let Some(v) = list().into_iter().find(|v| v.session_id == "chat-1") {
                break v.id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        resolve(&handle, &[id], false, Scope::Once);
        assert!(again.await.unwrap().unwrap_err().contains("Ditolak"));

        // Ending the run forgets the grants and rejects whatever is still waiting.
        let (h, p, t) = (handle.clone(), pool.clone(), token.clone());
        let stuck = tokio::spawn(async move { ask(&h, &p, &t, "delete_item", &json!({ "item_id": "z" })).await });
        while !list().iter().any(|v| v.session_id == "chat-1") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        release(&handle, &token);
        assert!(stuck.await.unwrap().is_err());
        assert!(!is_agent_token(&token));
        assert!(list().iter().all(|v| v.session_id != "chat-1"));
    }

    #[test]
    fn deleting_sales_needs_its_own_grant() {
        let (a, b) = (mint("s-del-1"), mint("s-del-2"));
        assert!(!may_delete_sales(&a) && !may_delete_sales("kivo_mcp_external"));
        allow_sale_delete(&a);
        assert!(may_delete_sales(&a) && !may_delete_sales(&b));
        assert!(is_destructive("delete_sale"));
    }

    #[test]
    fn tokens_belong_to_one_run() {
        let a = mint("s1");
        let b = mint("s2");
        assert!(is_agent_token(&a) && is_agent_token(&b) && a != b);
        assert!(granted(&a, "x") == false);
        RUNS.lock().unwrap().get_mut(&a).unwrap().tools.insert("x".into());
        assert!(granted(&a, "x") && !granted(&b, "x"));
    }
}
