# 🚀 Kivo — Modern Multi-Branch POS & ERP Platform (v2.0.0)

<div align="center">

![Kivo Banner](https://raw.githubusercontent.com/AchiraStudio/kivo/main/demo/public/icon.png)

**Next-Generation Offline-First Point of Sale & Enterprise Resource Planning**  
*Engineered with Rust, Tauri 2.0, React 19, SQLite, and Supabase Cloud Sync.*

[![Release](https://img.shields.io/badge/version-2.0.0-blue.svg)](https://github.com/AchiraStudio/kivo/releases)
[![Rust](https://img.shields.io/badge/rust-2021%20edition-orange.svg)](https://www.rust-lang.org/)
[![Tauri](https://img.shields.io/badge/tauri-v2.0-24C8D8.svg)](https://tauri.app/)
[![React](https://img.shields.io/badge/react-v19-61DAFB.svg)](https://react.dev/)
[![TypeScript](https://img.shields.io/badge/typescript-v5.8-3178C6.svg)](https://www.typescriptlang.org/)
[![TailwindCSS](https://img.shields.io/badge/tailwind-v4.3-38B2AC.svg)](https://tailwindcss.com/)
[![SQLite](https://img.shields.io/badge/sqlite-offline--first-003B57.svg)](https://www.sqlite.org/)
[![Supabase](https://img.shields.io/badge/supabase-cloud--sync-3ECF8E.svg)](https://supabase.com/)
[![MCP](https://img.shields.io/badge/MCP-server%20built--in-8A63D2.svg)](https://modelcontextprotocol.io/)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

[Fitur Utama](#-fitur-utama-ekosistem-kivo) •
[Apa yang Baru](#-apa-yang-baru-di-versi-19) •
[MCP Server](#-kivo-mcp-server-hubungkan-claude--cursor) •
[Arsitektur Sistem](#-arsitektur-sistem) •
[Instalasi & Menjalankan](#-instalasi--menjalankan) •
[Konfigurasi BYOK](#-arsitektur-keamanan-byok-bring-your-own-key) •
[Hardware & POS](#-dukungan-hardware--printer-pos) •
[Struktur Kode](#-struktur-folder-proyek)

</div>

---

## 📖 Tentang Kivo

**Kivo** adalah platform manajemen bisnis, Point of Sale (POS), dan Enterprise Resource Planning (ERP) modern dengan arsitektur **Offline-First**, dirancang khusus untuk bisnis ritel, apotek, klinik, grosir, minimarket, dan F&B multi-cabang.

Berbeda dengan sistem POS konvensional yang bergantung penuh pada koneksi internet, Kivo memproses seluruh transaksi langsung di atas **database SQLite lokal berkecepatan tinggi** dengan engine backend native **Rust (Tauri 2.0)**. Transaksi kasir, pencarian ribuan SKU obat/barang, dan pencetakan struk thermal berjalan seketika.

Ketika internet aktif, sistem secara otomatis melakukan sinkronisasi dua arah (*bidirectional sync*) ke **Supabase Cloud** untuk mengonsolidasikan laporan penjualan, pergerakan stok antar-cabang, dan jurnal akuntansi secara terpusat.

Kivo dibangun dengan prinsip privasi mutlak: **100% Bring Your Own Key (BYOK)**. Tidak ada API key, database pihak ketiga, ataupun kredensial tersembunyi yang ditanam di dalam aplikasi.

Anda juga **tidak perlu menginstal aplikasi di setiap kasir**: staf dapat membuka kasir dari smartphone (iPhone/Android) atau tablet/iPad, lewat Wi-Fi toko atau lewat akses online.

---

## ✨ Apa yang Baru di Versi 1.9?

* **Menyambung perangkat kini harus diizinkan:** HP atau browser di Wi-Fi yang sama meminta **kode 8 karakter** dari PC utama (sekali per perangkat), lalu tetap masuk dengan akun. PC kasir kedua memakai link dari PC utama. Tombol **Cabut semua perangkat** memutus semuanya sekaligus. Lihat [Menyambungkan perangkat](#-menyambungkan-perangkat).
* **Kivo AI:** Claude Code, Codex, dan Antigravity di jendela sendiri, langsung tersambung ke data toko, dengan pemakaian limit, laporan, tugas harian, dan terminal CLI.

Catatan lengkap tiap versi: [GitHub Releases](https://github.com/AchiraStudio/kivo/releases).

### 🔗 Menyambungkan perangkat

| Perangkat | Caranya |
| :--- | :--- |
| HP Android, satu Wi-Fi | Buka aplikasi Kivo, ketuk nama komputer kasir, ketik kode dari **Pengaturan ➔ Jaringan & Online**, lalu masuk dengan akun. |
| HP atau tablet lewat browser | Buka alamat yang tampil di atas kode pada PC utama, ketik kodenya, lalu masuk. |
| Dari luar toko | Nyalakan **akses online** di PC utama, lalu scan QR dari aplikasi Kivo. QR itu langsung masuk dengan akun Anda, jadi jangan dibagikan. |
| PC kasir kedua, satu Wi-Fi | Di layar setup pilih **Hubungkan ke PC Utama**, pilih komputernya, ketik kode dari PC utama dan akun pemilik atau admin. Data tersalin, lalu mulai ulang Kivo. |
| PC kasir di tempat lain | Tempel link dari PC utama di **Pengaturan ➔ Jaringan & Online**. |

Setelah memperbarui dari versi sebelum 1.9.4, perbarui semua perangkat bersamaan dan sambungkan ulang.

---

## ⚡ Fitur Utama Ekosistem Kivo

```
┌────────────────────────────────────────────────────────────────────────┐
│                              EKOSISTEM KIVO                            │
├──────────────┬──────────────┬──────────────┬─────────────┬─────────────┤
│   Kivo POS   │Kivo Inventory│  Purchasing  │ Accounting  │   Kivo AI   │
│  Kasir Kilat │Multi-Satuan  │ Order & HPP  │ Buku Besar  │ Asisten &   │
│ Split Bayar  │Batch & Exp   │ Penerimaan   │ Laba Rugi   │ MCP Server  │
│ Cetak Struk  │Stock Opname  │ Hutang (AP)  │ Neraca      │             │
├──────────────┴──────────────┴──────────────┴─────────────┴─────────────┤
│                          Kivo Cloud & LAN                              │
│       Sinkronisasi 34 Tabel Supabase  ·  Peer-to-Peer Tanpa Internet   │
└────────────────────────────────────────────────────────────────────────┘
```

### 1. 🛒 Kivo POS (Point of Sale & Kasir Kilat)
* **Pencarian Kilat & Scanner Barcode:** Pencarian instan ribuan SKU, scanner hardware (USB/Bluetooth) dan **scan via kamera**, serta navigasi kategori sekali klik.
* **Manajemen Sesi Kasir (Cash Shifts):** Kas modal awal saat buka shift, pencatatan kas masuk/keluar, dan rekonsiliasi kas laci saat tutup shift.
* **Split Payment & Multi-Payment:** Tunai, QRIS, Transfer Bank, Kartu Debit/Kredit, dan Piutang Pelanggan (*Credit Limit*) dalam satu transaksi.
* **Mesin Promosi Otomatis:**
  - BOGO (*Buy One Get One*)
  - Diskon Persentase & Potongan Nominal
  - Harga Grosir Bertingkat (*Tiered Quantity Pricing*)
  - Promo Bundling Paket
  - Diskon Khusus Member & VIP
* **Retur Penjualan (Sales Return):** Retur penuh atau sebagian per faktur dengan pengembalian stok otomatis ke kartu stok.
* **Loyalitas Pelanggan:** Poin belanja, batas piutang (*credit limit*), dan masa berlaku kartu member.
* **Kustomisasi Total & Negosiasi Harga:** Ubah total bayar manual untuk transaksi tawar-menawar grosir dengan pencatatan selisih otomatis.

### 2. 📦 Kivo Inventory & Katalog Produk
* **Hierarki Multi-Satuan:** Konversi satuan bertingkat (contoh: *Karton ➔ Box ➔ Strip ➔ Tablet*) dengan pengali dan harga jual independen per satuan.
* **Manajemen Batch & Tanggal Kadaluarsa:** Pelacakan nomor batch, pengingat kadaluarsa dini (*early expiry alert*), dan badge obat resep dokter (**`Rx`**).
* **Stock Opname Digital:** Hitung fisik berkala dengan rekap selisih (*variance*) dan jurnal penyesuaian otomatis. Scan barcode untuk menambah hitungan satu per satu.
* **Tambah Stok Massal & Penerimaan Langsung:** Input stok cepat dengan scanner hardware maupun kamera.
* **Kartu Stok Mendalam (Stock Ledger):** Rekam jejak seluruh mutasi: Penjualan, Pembelian, Retur, dan Penyesuaian Manual.

### 3. 📥 Kivo Purchasing & Pengadaan Barang
* **Surat Pesanan / Purchase Order (PO):** PO resmi ke supplier dengan estimasi biaya dan tanggal perkiraan kirim.
* **Penerimaan Barang (Goods Receipt):** Verifikasi barang datang terhadap PO atau penerimaan langsung (*Direct Receive*).
* **Perhitungan HPP / COGS Otomatis:** HPP diperbarui setiap kali ada barang masuk gudang.
* **Manajemen Hutang Usaha (Accounts Payable):** Jatuh tempo faktur supplier dan riwayat cicilan hutang.

### 4. 📑 Kivo Double-Entry Accounting (Akuntansi Terintegrasi)
* **Jurnal Otomatis:** Setiap transaksi kasir, pembelian, retur, dan mutasi kas membentuk jurnal debit/kredit tanpa input akuntan manual.
* **Bagan Akun (COA):** Hierarki standar (Aset Lancar, Kas & Bank, Piutang, Persediaan, Kewajiban, Ekuitas, Pendapatan, HPP, Beban Operasional).
* **Laporan Keuangan Standar:**
  - Laporan Laba Rugi (*Profit & Loss Statement*)
  - Laporan Neraca (*Balance Sheet*)
  - Neraca Saldo (*Trial Balance*)
* **Valuasi Persediaan:** Pilihan **Average (Rata-rata)**, **FIFO**, atau **LIFO**.

### 5. 🤖 Kivo AI (Claude Code, Codex, Antigravity)
* **Jendela AI tersendiri:** Tombol AI di title bar membuka jendela chat yang menjalankan CLI agent di PC ini dengan akun Anda sendiri.
* **Langsung tersambung ke data toko:** Kivo MCP dipasang otomatis, tanpa API key dan tanpa setup manual.
* **Pilih sendiri:** asisten, model, effort, dan internet di kotak pesan; alat, perintah, dan pengaturan lain di menu.
* **Tampilan ringkas (2.0):** satu kolom riwayat per hari, percakapan lebar, dan kartu laporan saat AI melapor.
* **Perubahan data minta persetujuan:** perubahan lewat alat toko Kivo disetujui dulu oleh Anda. Pemilik bisa mengunci asisten menjadi baca saja.
* **Riwayat tersimpan:** chat lama bisa dibuka, dicari, diganti nama, dan dilanjutkan.
* **Kunci oleh pemilik:** model, effort, dan hak ubah data bisa dikunci per pengguna dan per PC.
* **Ringkas otomatis:** saat percakapan mencapai batas konteks (bawaan 400 ribu token, bisa diubah atau dimatikan di meteran Konteks), AI meringkasnya lalu lanjut di percakapan baru. Berlaku untuk semua CLI. Isi chat di layar tetap utuh.
* **Lampiran apa saja:** gambar (tempel langsung dengan Ctrl+V, dari clipboard atau link gambar di internet), PDF, Excel, Word, PowerPoint, CSV, teks, dan semua jenis file lain, lewat tombol klip atau diseret ke kotak pesan. File disimpan di PC lalu dibuka asisten lewat alat baca file miliknya sendiri (PDF, Excel, Word, dan PowerPoint dibuatkan salinan teks otomatis), jadi tidak ada batas panjang pesan. Maksimal 10 file (50 MB per file) dan 6 gambar (8 MB per gambar, gambar besar dikecilkan otomatis).
* **Pemakaian & limit:** sisa limit 5 jam dan mingguan tiap asisten tampil di bar atas dan menu (Claude Code, Antigravity per kelompok model, Codex).
* **Hemat bawaan:** chat baru memakai model termurah (Haiku, Hydrogen) dengan effort sedang, kecuali pemilik mengunci atau menetapkan bawaan lain.
* **Kunci model termurah:** di Bawaan & kunci AI ada tombol sekali klik yang mengunci PC atau pengguna ke Haiku (Claude Code) dan Hydrogen (Antigravity) dengan effort sedang dan tinggi saja.
* **Laporan:** tombol Lapor menampung bug, permintaan fitur, dan perbaikan. Asisten AI melapor sendiri lewat alat `report_issue` tanpa persetujuan (nama asisten dan error alat terakhir ikut dicatat), dan membaca laporan lewat `list_reports`. Tombol Laporkan di bawah jawaban membuat laporan dari chat itu untuk diperiksa dulu. Kivo juga membuat laporan otomatis kalau asisten gagal menjawab. Siapa pun bisa melapor tanpa akun lewat halaman masuk. Laporan dikirim otomatis ke pengembang lewat email jika build memakai `KIVO_REPORT_URL` (lihat `docs/report-relay`); tanpa itu laporan menunggu di PC. Nama akun Windows di jalur file tidak ikut terkirim.
* **Tugas harian:** pemilik bisa menjadwalkan perintah untuk asisten pada jam tertentu (misalnya laporan penjualan harian) dan mengirim hasilnya ke email lewat SMTP toko (Gmail butuh sandi aplikasi). Kivo harus terbuka pada jamnya; tugas yang terlewat berjalan saat Kivo dibuka di hari yang sama. Tugas hanya membaca data toko. Sandi SMTP tidak ikut tersalin ke database cadangan atau ekspor.
* **Impor riwayat:** pemilik bisa membawa chat lama dari Claude Code, Codex, dan Antigravity di PC ini ke riwayat Kivo. Pesan berikutnya melanjutkan percakapan aslinya. Antigravity menyimpan isi chat dalam format tertutup, jadi hanya pesan pertamanya yang tampil.
* **Status jawaban:** Menunggu, Berpikir, Menganalisis, lalu Menulis. Panah di baris status membuka daftar alat dan perintah yang dipakai.
* **Pembersihan otomatis:** pembaruan ini menghapus pintasan "Kivo + AGY" dan folder `%LOCALAPPDATA%\KivoAIO` sisa script setup lama (hanya file milik script itu). Kivo dan agy tidak dihapus.

### 6. ☁️ Kivo Cloud & Multi-Branch Sync
* **Sinkronisasi 34 Tabel Supabase:** Data master, transaksi, promo, dan jurnal tersinkronisasi antar cabang.
* **Pencegahan Sync-Loop:** Flag `updated_by` mencegah loop data bolak-balik antara kasir dan cloud.
* **Multi-Tenant Workspace:** Buat workspace baru atau hubungkan cabang lain dengan **Kode Undangan**.
* **Fitur Nuke Data Cloud:** Kosongkan transaksi & katalog uji coba di cloud dengan jaminan akun user dan workspace tetap aman.

### 7. 🌐 Kivo LAN Sync (Jaringan Lokal Tanpa Internet)
* **Peer-to-Peer Kasir Lokal:** Kasir di toko yang sama saling terhubung melalui Wi-Fi / LAN tanpa internet.
* **UDP Auto-Discovery:** Menemukan terminal server Kivo lain di jaringan lokal secara otomatis.

---

## 🔌 Kivo MCP Server (Hubungkan Claude / Cursor)

Sejak v1.5.4, Kivo menyertakan server **Model Context Protocol (MCP)** bawaan sehingga klien AI eksternal dapat membaca dan mengelola data Kivo Anda.

| | |
| :--- | :--- |
| **Endpoint** | `http://127.0.0.1:3700/mcp` (Streamable HTTP, protokol `2025-03-26`) |
| **Health check** | `http://127.0.0.1:3700/mcp/health` |
| **Autentikasi** | `Authorization: Bearer kivo_mcp_...` |
| **Jangkauan** | Hanya `127.0.0.1` (tidak dapat diakses dari perangkat lain) |
| **Platform** | Aplikasi desktop (tidak aktif di Android/iOS) |
| **Jumlah tool** | 61 tool, dengan anotasi *read-only* / *destructive* |
| **Panduan untuk agen AI** | Dikirim otomatis pada `initialize` (field `instructions`) dan tersedia sebagai resource `kivo://docs/instructions` |

### Cara Menghubungkan
1. Jalankan Kivo desktop (`npm run tauri dev` atau aplikasi terinstal). Server aktif otomatis.
2. Buka **Pengaturan ➔ MCP Server**, lalu salin **Bearer token**.
3. Tambahkan ke klien MCP Anda. Contoh **Claude Code**:
   ```bash
   claude mcp add --transport http kivo http://127.0.0.1:3700/mcp \
     --header "Authorization: Bearer <token-anda>"
   ```
   Untuk Claude Desktop, Cursor, atau Antigravity, gunakan tombol **salin konfigurasi** di halaman pengaturan (JSON `mcpServers` siap tempel).
4. Gunakan tombol **Regenerate** bila token bocor. Seluruh klien harus diperbarui dengan token baru.

### Tool yang Tersedia
| Kategori | Tool |
| :--- | :--- |
| **Inventaris** | `search_items` (mendukung `fields`, filter kategori/merek, urutan), `get_item_detail`, `add_item`, `bulk_add_items`, `update_item` (harga per satuan/tier & harga bertingkat qty), `bulk_update_items` (mode `updates` atau aturan `adjust`, dengan `dry_run`), `delete_item` |
| **Stok** | `get_stock_overview`, `get_low_stock_alerts`, `get_expiring_items`, `get_stock_valuation`, `adjust_stock`, `bulk_stock_opname` |
| **Analisis & Kalkulasi** | `get_margin_report` (margin/markup + harga target), `get_reorder_suggestions` (saran restok dari kecepatan penjualan), `get_dead_stock` (modal yang mengendap), `get_abc_analysis` (Pareto A/B/C), `get_data_quality_report` (audit katalog), `get_supplier_price_comparison` (pemasok termurah per barang), `get_purchase_history` (riwayat faktur pembelian) |
| **Katalog** | `get_categories`, `add_category`, `update_category`, `delete_category`, `get_brands`, `add_brand`, `update_brand`, `delete_brand` |
| **Pembelian** | `get_suppliers`, `add_supplier`, `update_supplier`, `toggle_supplier_active`, `get_purchase_orders`, `create_purchase_order`, `get_purchase_order_lines`, `cancel_purchase_order`, `receive_goods_direct` |
| **Pelanggan & Klinik** | `get_customers`, `add_customer`, `update_customer`, `toggle_customer_active`, `get_health_records`, `save_health_record` |
| **Penjualan & Promo** | `get_sales`, `get_sales_summary`, `get_top_selling_items`, `get_sales_by_payment_method`, `get_promos`, `toggle_promo_active`, `delete_promo` |
| **Akuntansi** | `get_accounts`, `create_account`, `update_account`, `record_cash_in`, `record_cash_out`, `get_profit_loss`, `get_balance_sheet` |
| **Admin (terbatas)** | `get_users`, `add_user`, `get_workspaces`, `create_workspace` |

> 💡 **Ubah harga massal dengan aman:** panggil `bulk_update_items` dengan `adjust` (mis. naikkan harga satu merek 5% dibulatkan ke 100, atau harga = modal × 1,25). Mode `adjust` secara bawaan *dry run*: hasilnya hanya pratinjau (nilai lama → baru) sampai Anda mengulang dengan `dry_run: false`.

> ⚠️ Tool bertanda tulis mengubah **data produksi** secara langsung. Kontrol admin destruktif (reset database, ubah hak akses, hapus user, konfigurasi cloud/API key) sengaja **tidak** diekspos. Perlakukan token seperti password.

---

## 🏛️ Arsitektur Sistem

Kivo menggabungkan keandalan sistem native desktop dengan fleksibilitas antarmuka web modern:

```mermaid
flowchart TD
    subgraph Host ["Komputer Kasir Induk (Desktop Tauri 2.0)"]
        HostUI["Desktop UI (React 19 + Tailwind v4)"]
        TauriCore["Tauri v2 IPC Core (Rust)"]
        SQLite[("Local SQLite Database\n(34 Synced Tables, WAL Mode)")]
        LANServer["Embedded Rust LAN Server\n(HTTP & RPC Port 3699)"]
        MCPServer["Embedded MCP Server\n(127.0.0.1:3700, Bearer Auth)"]
        SyncWorker["Background Cloud Sync Worker"]
    end

    subgraph MobileTerminals ["Perangkat Kasir Tambahan (Zero-Install)"]
        Phone["Smartphone Kasir (Browser)"]
        Tablet["iPad / Tablet Kasir (Browser)"]
    end

    subgraph McpClients ["Klien MCP (Lokal)"]
        Claude["Claude Desktop / Claude Code"]
        Cursor["Cursor / Antigravity"]
    end

    subgraph CloudInfra ["Supabase Cloud BYOK"]
        SupaDB[("PostgreSQL Remote\n(RLS, Realtime, Triggers)")]
    end

    HostUI <-->|Tauri IPC| TauriCore
    TauriCore <-->|Local Read/Write| SQLite
    TauriCore --> LANServer
    TauriCore --> MCPServer

    Phone <-->|Wi-Fi HTTP/RPC| LANServer
    Tablet <-->|Wi-Fi HTTP/RPC| LANServer
    Claude <-->|MCP over HTTP| MCPServer
    Cursor <-->|MCP over HTTP| MCPServer

    SyncWorker <-->|REST API + WebSockets| SupaDB
```

---

## 🛡️ Arsitektur Keamanan BYOK (Bring Your Own Key)

1. **Tanpa Kredensial Bawaan:** installer rilis tidak membawa kunci API atau kredensial Supabase. Anda memasukkan milik Anda sendiri.
2. **Tanpa Compile-Time Leaks:** Makro `option_env!` telah dihapus seluruhnya dari backend Rust, mencegah kebocoran env mesin developer ke aplikasi pengguna.
3. **Penyimpanan Terisolasi:** Kredensial Supabase disimpan di SQLite lokal (`global_settings`) dan `localStorage` pengguna.
4. **Pembersihan Cloud Aman (Safe Cloud Nuke):** Dirancang hierarkis (child-to-parent) dan **mengecualikan secara mutlak** tabel `users`, `user_roles`, `workspaces`, dan `workspace_members`.
5. **MCP Hanya Lokal & Berautentikasi:** Server MCP hanya mendengarkan di `127.0.0.1`, mewajibkan Bearer token, dan tidak mengekspos kontrol admin destruktif.

---

## 💻 Instalasi & Menjalankan

### Persyaratan Sistem
* **Sistem Operasi:** Windows 10/11 (64-bit), macOS 11+, atau Linux
* **Node.js:** v18.0.0 atau lebih baru (direkomendasikan v20+)
* **Rust:** v1.75.0 atau lebih baru (`rustup toolchain install stable`)
* **Build Tools Windows:** C++ Build Tools (via Visual Studio Installer)
* **Android (opsional):** Android Studio + SDK/NDK untuk build APK

### Langkah Menjalankan Aplikasi

1. **Clone Repositori:**
   ```bash
   git clone https://github.com/AchiraStudio/kivo.git
   cd kivo
   ```

2. **Instal Dependensi Frontend:**
   ```bash
   npm install
   ```

3. **Jalankan Aplikasi Desktop (Development Mode):**
   ```bash
   npm run tauri dev
   ```
   *Server MCP otomatis aktif di `http://127.0.0.1:3700/mcp`.*

4. **Jalankan Situs Showcase (demo langsung):**
   ```bash
   npm run demo:dev      # http://localhost:1430
   npm run demo:build    # hasil di demo/dist
   ```
   Situs ini menjalankan **UI Kivo yang asli** (dari `src/`) di browser dengan host tiruan di memori, jadi selalu mengikuti tampilan terbaru. Situs bisa dihosting di Cloudflare Pages/Netlify/Vercel (root `demo`, build `npm run build`, output `dist`) atau di GitHub Pages (opsional: Source *GitHub Actions* + variabel repo `DEMO_GITHUB_PAGES=true`); tombol unduh selalu membaca rilis terbaru dari GitHub. Detail di [`demo/README.md`](demo/README.md).

5. **Build Installer Windows (.exe / .msi):**
   ```bash
   npm run tauri build
   ```
   *Installer tersedia di `src-tauri/target/release/bundle/`.*

6. **Build APK Android (opsional):**
   ```bash
   npm run android:init       # sekali saja (proyek gen/android sudah ada di repo)
   npm run android:apk        # debug APK
   npm run android:apk:release
   npm run android:apk:universal
   ```
   Di Linux/macOS (atau CI) cukup: `npm run tauri -- android build --apk`.

### 📱 Aplikasi Android

Aplikasi Android punya dua cara pakai, dipilih saat pertama dibuka:

* **Terhubung ke komputer kasir (disarankan):** HP menjadi terminal untuk Kivo desktop lewat Wi-Fi yang sama. Lihat [Menyambungkan perangkat](#-menyambungkan-perangkat). Stok, penjualan, dan laporan selalu sama dengan komputer.
* **Mandiri:** HP menyimpan database sendiri (SQLite lokal), lengkap dengan Setup Wizard dan sinkronisasi cloud.

Antarmuka HP memakai bilah bawah dengan tombol **Kasir** di tengah, penanda koneksi ke komputer kasir, menu bergaya *bottom sheet*, dan tombol Kembali Android yang menutup panel sebelum keluar aplikasi. Pemindaian barcode memakai kamera HP (izin kamera diminta saat pertama dipakai).

* **Pembaruan otomatis:** aplikasi memeriksa rilis GitHub saat dibuka dan saat kembali ke latar depan. Bila ada versi baru, muncul panel *Pembaruan tersedia*; ketuk **Perbarui** dan APK diunduh, diperiksa (checksum dan kunci tanda tangan), lalu dibuka di pemasang Android. Android meminta izin *Pasang aplikasi tidak dikenal* untuk Kivo satu kali saja. Agar pembaruan bisa menimpa versi lama, setiap rilis harus ditandatangani dengan kunci yang sama (lihat di bawah).
* **Input pelanggan cepat:** tombol **+ Pelanggan** membuka formulir bergaya *bottom sheet* dengan keypad nomor HP, pilihan tier satu ketukan, masa berlaku member (+1/3/6/12 bulan), dan **Simpan + Baru** untuk memasukkan banyak pelanggan berturut-turut. Daftar pelanggan menampilkan filter tier, penanda member yang akan habis, tombol telepon/WhatsApp, dan **Perpanjang** satu ketukan. Di kasir, **Pelanggan baru** langsung memilih pelanggan yang baru dibuat untuk transaksi berjalan.

### 🚢 Rilis (Windows + Android sekaligus)

Mendorong tag versi membangun installer Windows **dan** APK Android, lalu menerbitkannya dalam satu GitHub Release:

```bash
# naikkan versi di package.json, src-tauri/tauri.conf.json, dan src-tauri/Cargo.toml, lalu:
git tag v1.5.6 && git push origin v1.5.6
```

Workflow `release.yml` baru menerbitkan rilis bila `.exe`/`.msi` **dan** `.apk` sudah terlampir. Menjalankan workflow lewat **Run workflow** hanya membangun dan menyimpan hasilnya sebagai artifact tanpa menerbitkan apa pun.

**Penandatanganan APK.** Agar APK versi baru bisa menimpa versi lama di HP, tanda tangani dengan kunci yang sama setiap rilis. Buat kunci sekali saja, simpan baik-baik, dan jangan commit ke repositori:

```bash
keytool -genkeypair -v -keystore kivo-release.jks -alias kivo \
  -keyalg RSA -keysize 2048 -validity 10000
base64 -w0 kivo-release.jks   # salin hasilnya ke secret ANDROID_KEYSTORE_BASE64
```

Tambahkan empat secret di *Settings → Secrets and variables → Actions*: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`. Tanpa secret ini APK tetap terbangun, tetapi ditandatangani dengan kunci debug sementara (workflow menampilkan peringatan) dan tidak bisa menimpa APK yang ditandatangani dengan kunci lain. Untuk build lokal, taruh `storeFile` (path absolut), `storePassword`, `keyAlias`, `keyPassword` di `src-tauri/gen/android/keystore.properties` (sudah di-gitignore).

---

## 🚀 Panduan Pengaturan Pertama Kali (Setup Wizard)

Saat pertama kali membuka aplikasi di komputer baru, Kivo menampilkan **Onboarding Setup Wizard**:

1. **Pilih Mode:**
   * **Buat Toko Baru:** Mulai database toko baru dari nol (offline).
   * **Gabung Workspace:** Masukkan kode undangan dari cabang utama untuk sinkronisasi katalog.
2. **Profil Toko:** Nama toko, nama cabang, nomor telepon, alamat, dan logo struk.
3. **Integrasi Supabase Cloud (BYOK - Opsional):**
   * Buat project gratis di [supabase.com](https://supabase.com).
   * Buka **SQL Editor** di Supabase, lalu jalankan [`supabase_full_bootstrap.sql`](supabase_full_bootstrap.sql).
   * Salin **Project URL** dan **Anon Key** ke setup wizard.
4. **Kivo AI (Opsional):**
   * Setelah masuk, tekan tombol AI di title bar lalu hubungkan akun Claude, ChatGPT, atau Google Anda.
5. **Buat Akun Pemilik (Master Owner):** Tentukan username dan password untuk akun administrator tertinggi.
6. **Selesai:** Anda langsung diarahkan ke Dashboard utama.

---

## 🖨️ Dukungan Hardware & Printer POS

Kivo mendukung printer thermal POS melalui protokol **ESC/POS** standar dan driver **HPRT Windows SDK**:

* **Koneksi:** USB, Network (LAN / Ethernet TCP/IP), dan Bluetooth.
* **Ukuran Kertas:** 58mm dan 80mm.
* **Fitur Struk:**
  - Cetak logo toko monokrom di header struk.
  - Cetak otomatis saat pembayaran sukses (*Auto-Print*).
  - Pembuka laci uang otomatis (*Auto Cash Drawer Kick* via pin RJ11).
  - Pemotong kertas otomatis (*Auto Paper Cut*).
* **Scanner Barcode:** Scanner USB/Bluetooth (mode keyboard wedge) dan kamera perangkat.
* **Konfigurasi:** **Pengaturan** ➔ tab **Printer & Hardware POS**.

---

## ⌨️ Shortcut Keyboard Kasir (POS Desktop)

| Tombol | Fungsi |
| :--- | :--- |
| `F1` | Buka Pencarian Cepat Produk / Barcode |
| `F2` | Buka Laci Kasir (Cash Drawer Kick) |
| `F3` | Pilih Pelanggan / Cek Poin Member |
| `F4` | Tahan Transaksi Sementara (Hold Bill) |
| `F7` | Lihat Riwayat & Cetak Ulang Nota |
| `F8` / `Alt+T` | Kustomisasi / Tawar Total Harga Manual |
| `Alt+H` | Edit Harga Baris Barang yang Dipilih |
| `Alt+S` | Edit Subtotal Baris Barang yang Dipilih |
| `End` / `Space` | Langsung ke Layar Pembayaran & Checkout |
| `Esc` | Tutup Modal / Dialog yang Aktif |

---

## 🗂️ Struktur Folder Proyek

```
kivo/
├── src/                          # Frontend (React 19 + Vite + Tailwind v4)
│   ├── components/
│   │   ├── ai/                   # Modal & Widget Kivo AI Chat
│   │   ├── common/               # HostQrModal, KivoLogo, ConfirmModal
│   │   ├── layout/               # AppHeader, BottomIsland, MobileNav, MobileMenuDrawer
│   │   └── ui/                   # Modal, Drawer, TabBar, Select, Toast, BarcodeCameraModal
│   ├── pages/
│   │   ├── accounting/           # Akuntansi, Jurnal, Laba Rugi, Neraca
│   │   ├── inventory/            # Stok, Katalog, Multi-Satuan, Opname
│   │   ├── onboarding/           # Setup Wizard pertama kali
│   │   ├── pos/                  # Kasir POS, Pembayaran, Struk, Retur
│   │   ├── purchasing/           # Pesanan Pembelian (PO), Penerimaan
│   │   ├── reports/              # Laporan Penjualan, Laba, Mutasi
│   │   └── settings/             # Umum, Cloud, Hardware, User, MCP Server
│   ├── hooks/                    # useRealtimeSync, useBarcodeScanner
│   ├── lib/                      # API Client, agent, Supabase, Permissions, ESC/POS
│   └── store/                    # State Management (Zustand)
├── src-tauri/                    # Backend Desktop (Rust + Tauri v2)
│   ├── src/
│   │   ├── commands/             # Handler Tauri (POS, Sync, AI, LAN, MCP)
│   │   ├── db/                   # Koneksi SQLite & 61 file migrasi SQL
│   │   └── lib.rs                # Entry point & registrasi command
│   ├── gen/android/              # Proyek Android (Tauri Mobile)
│   ├── Cargo.toml                # Dependensi Rust
│   └── tauri.conf.json           # Konfigurasi Window, Bundle, dan Versi
├── demo/                         # Situs showcase: UI Kivo asli + host tiruan (lihat demo/README.md)
├── scripts/                      # Skrip build (termasuk build APK Android)
├── hprt-sdk/                     # SDK vendor printer HPRT (lokal saja, tidak di-commit; ada di .gitignore)
├── supabase_full_bootstrap.sql   # Skrip DDL lengkap untuk Supabase Cloud
└── supabase_full_schema.sql      # Skrip skema referensi
```

---

## 📄 Lisensi

Proyek ini dilisensikan di bawah lisensi **MIT License** — silakan gunakan, pelajari, dan kembangkan untuk kebutuhan bisnis Anda.

<div align="center">
  <sub>Dibangun dengan dedikasi oleh <strong>Achira Studio</strong> untuk kemajuan UMKM & bisnis ritel modern di Indonesia.</sub>
</div>
