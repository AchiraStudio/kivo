# Laporan otomatis (report relay)

Kivo mengirim setiap laporan bug, permintaan fitur, dan crash ke skrip ini, lalu skrip
mengirimkannya ke email kamu. Pengguna tidak perlu melakukan apa pun.

## Pasang (sekali saja, sekitar 5 menit)

1. Buka <https://script.google.com> dengan akun Google yang akan menerima laporan, pilih **Proyek baru**.
2. Ganti isi `Code.gs` dengan file [`Code.gs`](./Code.gs) ini, lalu simpan.
3. **Deploy > Deployment baru > Aplikasi web**.
   - Jalankan sebagai: **Saya**
   - Yang memiliki akses: **Siapa saja**
4. Setujui izin mengirim email, lalu salin **URL aplikasi web** (berakhiran `/exec`).
5. Di GitHub: **Settings > Secrets and variables > Actions > Variables > New repository variable**,
   nama `KIVO_REPORT_URL`, isi dengan URL tadi.

Rilis berikutnya sudah mengirim laporan. Untuk build lokal, set `KIVO_REPORT_URL` sebelum `npm run tauri build`.

Laporan yang dibuat sebelum URL terpasang disimpan di PC toko dan terkirim setelah PC itu memakai
build yang sudah punya URL.

## Uji

```bash
curl -L -H "Content-Type: application/json" \
  -d '{"kind":"bug","title":"Tes relay","details":"Halo"}' "URL_KAMU/exec"
```

Jawaban `{"ok":true}` dan satu email masuk berarti berhasil.

## Opsional: juga buat GitHub issue

Di **Setelan proyek > Properti skrip** tambahkan:

| Properti | Isi |
| --- | --- |
| `GITHUB_REPO` | `AchiraStudio/nama-repo-privat` |
| `GITHUB_TOKEN` | fine-grained token, hanya repo itu, izin **Issues: Read and write** |
| `REPORT_TO` | alamat email penerima, kalau bukan akun yang men-deploy |

Repo harus **privat**: skrip menolak menulis ke repo publik, karena laporan bisa memuat data toko.

## Yang terkirim

Judul, detail, jenis, sumber, nama toko, versi aplikasi, sistem operasi, waktu, dan jumlah kejadian.
Nama staf yang melapor tidak dikirim. Siapa pun yang punya URL bisa mengirim email ke kamu lewat
skrip ini; batasnya 80 per hari.
