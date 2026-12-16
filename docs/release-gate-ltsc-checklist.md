# Gerbang Rilis Pertama Lobby — Checklist Tes LTSC

Untuk Feunix, di laptop Windows 10 IoT Enterprise LTSC Build 19044.
Tidak ada rilis yang diterbitkan sebelum hasil gerbang ini disetujui Feunix.

## Installer yang dites

- Versi produk: Lobby 0.1.0, commit main `91370e9`
  (PR #13 merged, CI pasca-merge hijau: ci run 49517650506,
  codeql run 49517650407).
- Unduh artifact `lobby-pr5-nsis` (8.422.315 B) dari halaman run
  https://github.com/feunix-main/Lobby/actions/runs/49517650506
  bagian Artifacts di bawah. Perlu login GitHub. Ini artifact CI,
  bukan GitHub Release.
- Ekstrak zip, installer NSIS ada di dalamnya. Catat nama file
  persisnya di laporan hasil.

## Urutan tes yang disarankan

Kerjakan berurutan: offline dulu saat runtime belum ada, lalu
install dari nol online, lalu capture dan perilaku hidup. Sekali
runtime terpasang, tes offline tidak bisa diulang tanpa uninstall
runtime lagi.

### 1. Bootstrapper offline (runtime belum ada, tanpa jaringan)

Persiapan hati-hati:

1. Tutup Lobby dan aplikasi lain yang memakai WebView2.
2. Uninstall Lobby bila ada: Settings > Apps > Lobby > Uninstall.
3. Uninstall Microsoft Edge WebView2 Runtime:
   Settings > Apps > Microsoft Edge WebView2 Runtime > Uninstall.
   Bila tombol Uninstall tidak ada, berhenti dan lapor, jangan
   paksa hapus folder manual.
4. Putuskan jaringan: matikan Wi-Fi dan cabut kabel LAN.
5. Jalankan installer Lobby.

Hasil yang diharapkan (PASS):

- Installer tidak meminta admin/UAC.
- Kegagalan unduh runtime terbaca jelas sebagai state
  runtime-missing, bukan layar putih, bukan diam menggantung,
  bukan aplikasi setengah terpasang yang crash saat dibuka.
- Catat pesan persis yang tampil dan berapa lama sampai pesan itu
  muncul. Screenshot layar kegagalannya.

FAIL bila: layar putih, crash tanpa pesan, minta UAC, atau Lobby
terpasang tapi tidak bisa dibuka tanpa penjelasan.

Pemulihan: sambungkan jaringan lagi, lanjut tes 2.

### 2. Install dari nol (online, runtime belum ada)

1. Jaringan tersambung, runtime WebView2 masih belum ada.
2. Jalankan installer yang sama. Catat jam mulai.
3. Bila muncul Open File Security Warning Unknown Publisher,
   itu wajar sebelum signing; klik Run. SmartScreen biru penuh
   adalah temuan, catat.
4. Installer mengunduh WebView2 Runtime per-user lewat
   bootstrapper. Catat berapa lama sampai selesai dan apakah ada
   prompt UAC (seharusnya tidak ada).
5. Buka Lobby dari Start Menu.

PASS: Lobby terbuka bersih, sidebar 272px dan area akun tampil,
tidak ada layar putih, tidak ada error. Catat versi runtime yang
terpasang (Settings > Apps > Microsoft Edge WebView2 Runtime).

### 3. Capture live HWND 100% dan 125%

1. Settings > System > Display > Scale 100%. Buka Lobby,
   maksimalkan jendela. Screenshot jendela penuh (Win+Shift+S,
   pilih jendela Lobby), simpan `live-100.png`.
2. Ulangi di Scale 125%, simpan `live-125.png`. Bila Windows
   meminta sign out, lakukan, lalu buka Lobby lagi.
3. Di tiap skala, screenshot juga: roster dengan beberapa
   Character, Settings terbuka, dan scrollbar roster saat daftar
   panjang (tambah Character sampai daftar bisa digulir).

Kriteria PASS yang dinilai Lux dari piksel:

- Geometri: bingkai Paper B dan moat sejajar, tidak ada celah,
  tumpang tindih, atau potongan di tepi kanan/bawah; jendela
  tetap di dalam area kerja di kedua skala.
- Grain veil terlihat samar merata, tidak mengotori teks.
- Teks tajam, tidak ada fringe warna mengganggu.
- Scrollbar native terlihat ramping di roster dan area chrome.
- Sidebar tidak terpotong; label terpanjang terbaca utuh.

### 4. Tier switching hidup

1. Tambah atau pilih 4 Character, buka satu per satu bergantian.
2. Amati label tier: 1 Active, maksimal 2 Warm, sisanya
   Suspended lalu Discarded setelah jeda.
3. Buka Task Manager, catat RAM Lobby saat 1 Active + 2 Warm.
4. Kembali ke Character yang Discarded: halaman dimuat ulang,
   sesi login tetap ada.

PASS: cap 1 Active + 2 Warm ditegakkan, notice demotion muncul
di strip info-bar, tidak ada Character yang kehilangan sesi.

### 5. Routing fail-closed spot check

1. Di Proxy Pools, impor satu config Proton WireGuard asli.
   Assign ke satu Character, buka Character itu, pastikan
   label routing aktif dan halaman termuat.
2. Putuskan jaringan laptop sebentar atau matikan tunnel dari
   UI. Amati strip info-bar.

PASS: alert fail-closed tampil, halaman Character tidak diam-diam
lanjut lewat koneksi direct, dan Retry connection memulihkan
setelah jaringan kembali. Character standby tidak pernah
menghubungi Proton (slot tunggal tidak tertendang).

## Laporan hasil

Kirim ke Zen lewat Nyx/Eva: nama file installer, versi runtime,
durasi install, screenshot live-100/live-125 dan state lain,
catatan PASS/FAIL per nomor tes, dan pesan error persis bila ada.
Zen meneruskan screenshot ke Lux untuk QA piksel. Rilis pertama
hanya diterbitkan setelah Feunix menyetujui hasil gerbang ini.

## Signing dan minisign (langkah Feunix pribadi)

Zen tidak membuat atau menyimpan kunci apa pun.

### Minisign updater (wajib sebelum rilis pertama, gratis)

Di mesin tepercaya Feunix, dengan Node.js terpasang:

```text
pnpm dlx @tauri-apps/cli@2 signer generate -w ~/.tauri/lobby.key
```

Perintah meminta password untuk private key; simpan password itu
di password manager Feunix. Lalu:

1. Isi string public key (isi file `lobby.key.pub`) ke
   `plugins.updater.pubkey` di `src-tauri/tauri.conf.json`,
   dan set `bundle.createUpdaterArtifacts` menjadi `true`.
   Kirim public key-nya ke Zen untuk dimasukkan lewat PR;
   public key aman dibagikan.
2. Simpan isi file private key `lobby.key` sebagai GitHub
   Actions secret `TAURI_SIGNING_PRIVATE_KEY` dan passwordnya
   sebagai `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` di repo
   feunix-main/Lobby (Settings > Secrets and variables >
   Actions). Jangan pernah commit private key ke repo.
3. Backup private key + password di tempat aman offline.
   Kehilangan kunci ini berarti pengguna lama tidak bisa
   menerima update bertanda tangan dari kunci baru.

### Authenticode installer (berbayar, perlu persetujuan Feunix)

Tanpa Authenticode, installer menampilkan Unknown Publisher.
Pilihan umum: sertifikat code signing OV dari CA (berbayar
tahunan, validasi identitas), atau Azure Trusted Signing
(berbayar bulanan, syarat wilayah/identitas tertentu). Harga dan
syarat berubah; Zen tidak membeli apa pun. Bila Feunix setuju
jalur berbayar, Zen siapkan perbandingan harga terkini dan
integrasi CI-nya (sertifikat disimpan sebagai secret, signing di
workflow rilis). Alternatif gratis: rilis tanpa Authenticode
dulu, terima peringatan Unknown Publisher, minisign updater
tetap wajib.
