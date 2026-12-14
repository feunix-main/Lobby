# Lobby — Spek State Tepi v7 (pendamping DESIGN.md v7.0.0)

Ditulis ulang clean-slate 2026-12-13 dari draft era v6.1.0, mengikuti
permukaan beku `Lobby · Clean Test` v31 yang disetujui visual oleh
Feunix dan kunci teknis Lux+Zen (thread Direct Character Mail
`4b6df5c0-7c36-4ce4-a89e-ca7f27295dcd`, resolved 2026-12-13). Tujuannya
tetap: Zen tidak menebak state tepi saat implementasi. Urutan sumber
kebenaran: `tokens.css` > `DESIGN.md` v7.0.0 > dokumen ini > Space v31.

Aturan bersama semua state, tanpa pengecualian (DESIGN.md §1/§3/§4):

- Terminologi terlihat: **Character/Characters** di mana-mana; nol teks
  "Account", "Meta", "Muse" di UI. Nol shortcut/`cmdk`/keycap badge;
  semua aksi terlihat, klik langsung. Native saja: Tab, Enter, Space,
  Escape (+ Arrow di dropdown/menu terbuka).
- Dialog/konfirmasi = full-area chrome view, webview `IsVisible=false`,
  nol resize/reflow, nol modal melayang/backdrop/dialog native.
  Dropdown `.cselect` hanya di chrome views.
- Nol notifikasi/toast di sidebar 272px. Feedback rutin = crossfade
  inline di URL/status bar (pulih 2,5 detik, token generasi, pre-sync);
  alert penting = strip info-bar 32px yang selalu ter-reserve di puncak
  pane kanan, maks 1 aksi terlihat.
- Status tidak pernah hanya warna: micro-diamond 5px + label teks.
  Emerald hanya diamond online/latency; error = crimson `#D48A8F`.
- Standby: nol traffic, latency `null`, nol health check latar.
  `Test Exit IP` hanya dari klik user. Error tidak pernah diam-diam
  jatuh ke Direct dan tidak membocorkan detail kripto/kredensial.
- Visual v31 mengikat: Plus Jakarta Sans (mono hanya readout), Frosted
  Smoked Stone-Glass, nol `backdrop-filter`, motion token
  `--dur-fast/med/slow` (.12/.15/.18s) `--ease-out`,
  `prefers-reduced-motion` mematikan transform. Ringan di N100.

## 1. Warm ketiga saat cap penuh (1 Active + maks 2 Warm)

- Trigger: user menekan Warm pada Character ketiga sementara 2 Warm
  sudah terisi.
- Permukaan: full-area chrome view — bukan info-bar, bukan penolakan
  diam-diam — karena pilihannya berdampak ke stream latar Character lain.
- Copy: judul "Batas Warm penuh"; isi menyebut dua Character Warm saat
  ini (nama + RAM `tabular-nums`) dan Character yang ingin di-Warm,
  dengan penjelasan singkat bahwa batas 2 Warm menjaga laptop ringan.
- Aksi terlihat: untuk tiap Character Warm saat ini, tombol
  "Suspend <nama>, lalu Warm <nama baru>"; plus "Batal" yang
  mengembalikan fokus ke baris pemicu. Nol pilihan otomatis/LRU.
- Setelah dipilih: Character lama menjadi Suspended, yang baru Warm,
  feedback inline di URL/status bar mengonfirmasi pertukaran. Stream
  latar yang di-suspend berhenti — terbaca dari copy tombol.

## 2. Import `.conf` tidak valid / duplikat

- Trigger: file `.conf` gagal parse, field wajib hilang, atau config
  dengan identitas sama (nama + public key peer) sudah ada di pool.
- Permukaan: tetap di Proxy Pools (full-area chrome); error inline di
  permukaan import, terhubung `aria-describedby` ke kontrol file,
  crimson + label teks penyebab. Bukan info-bar saja.
- Copy membedakan kasus, tanpa menampilkan isi kunci:
  - Tidak valid: "File ini bukan config WireGuard yang bisa dibaca
    Lobby." + baris penyebab aman (section/field hilang, bukan nilai).
  - Duplikat: "Config ini sudah ada di pool sebagai <nama>." + aksi
    "Lihat config" dan "Impor sebagai salinan" (nama salinan disunting
    user).
  - Berhasil sebagian tidak ada: import atomik.
- Pemulihan terlihat: "Pilih file lain", "Batal". Config gagal tidak
  pernah masuk Standby dan tidak memicu traffic apa pun.

## 3. Vault import: passphrase salah

- Permukaan: tetap di Settings (full-area chrome); error inline di
  field passphrase, crimson + teks, fokus kembali ke field, isi field
  dikosongkan.
- Copy tunggal, tidak membedakan penyebab kripto: "Passphrase tidak
  membuka vault ini. Periksa lagi, atau pilih file lain." Tidak
  menyebut algoritma, tidak membedakan file rusak vs passphrase salah
  vs format lama.
- Bila Zen menerapkan rate-limit: "Terlalu banyak percobaan. Tunggu
  sebentar, lalu coba lagi." dengan tombol nonaktif + alasan terbaca,
  bukan spinner tanpa akhir.
- Vault yang ada tidak berubah sebelum import berhasil penuh.

## 4. Fail-Closed di tengah sesi

- Trigger: tunnel aktif putus saat Character sedang dipakai.
- Perilaku: **tidak** jatuh ke Direct. Webview disembunyikan
  (`IsVisible=false`, nol reflow), diganti full-area chrome view
  Fail-Closed; sidebar menunjukkan Character itu dengan label teks
  "Fail-Closed". Copy info-bar terkunci: "Tunnel dropped · Session
  paused — direct traffic blocked".
- Copy view: judul "Koneksi Character terputus dengan aman"; isi
  menyebut nama Character + config dan kalimat eksplisit "Character
  ini tidak dialihkan ke koneksi langsung." Exit IP lama tidak
  ditampilkan sebagai fakta kini; latency menjadi `null`.
- Aksi terlihat: "Coba sambungkan lagi" (satu-satunya pemicu traffic
  baru), "Pilih config lain" (konfirmasi kick slot tetap berlaku),
  "Tutup Character" (Suspend/Discard). Nol auto-reconnect diam-diam.
- Pulih: reconnect dari klik user menampilkan webview lagi tanpa
  resize; feedback inline "Tunnel <nama> aktif lagi".

## 5. Leak-check WebRTC/DNS gagal

- Tiga state tegas terpisah: **gagal** (crimson + label "Leak-check
  gagal"), **belum terverifikasi** (`--ink3` + label "Belum
  terverifikasi" — tidak disamakan dengan lulus maupun gagal), dan
  **lulus** (emerald diamond + label + cap waktu).
- Copy menyebut jalur yang bocor (WebRTC atau DNS) dan
  Character/config terkait, tanpa menampilkan IP asli di permukaan
  yang mudah ter-screenshot; detail IP hanya di live logs mono yang
  dibuka eksplisit.
- Aksi terlihat: "Jalankan leak-check lagi" (hanya dari klik), "Buka
  Proxy Pools", dan bila Character terkait sedang Active, tombol
  eksplisit untuk Suspend sampai beres — bukan tindakan otomatis.
- Hasil lama diberi cap waktu; hasil basi tidak ditampilkan "aman".

## 6. Banner auto-updater (minisign)

Empat state, satu permukaan tenang di chrome (strip info-bar atau
baris di Settings/Diagnostics; bukan overlay di atas webview):

- **Tersedia**: "Lobby <versi> tersedia." + "Unduh" dan "Nanti"
  (menyembunyikan banner sesi ini saja, tanpa badge).
- **Mengunduh**: label + progres persen `tabular-nums`; lebar tombol
  tidak berubah; nol animasi berat.
- **Gagal verifikasi minisign**: crimson + "Update tidak terverifikasi
  — tidak dipasang." + "Coba lagi" dan "Lihat log". Tidak pernah
  menawarkan "pasang tetap".
- **Siap restart**: "Update siap. Restart Lobby untuk memasangnya." +
  "Restart sekarang" dan "Nanti". Restart tidak pernah otomatis;
  copy menyebut Character yang akan tertutup bila ada.

## 7. Pencarian tanpa hasil & daftar kosong (first run)

- Tanpa hasil: satu baris tenang di sidebar, "Tidak ada Character
  cocok dengan '<kata>'." + tombol "Bersihkan pencarian". Grup kosong
  tidak menampilkan judul grup. Bukan error: `--ink3`, tanpa ikon
  peringatan.
- First run: sidebar menampilkan wordmark SAND + satu kalimat sambutan
  dan tombol utama "+ New Character" membuka Add Character full-area;
  pane kanan permukaan chrome tenang dengan langkah berikutnya
  terlihat (tambah Character, lalu atur proxy pool). Nol carousel,
  nol shortcut hint.
- Semua Character dihapus → Empty State yang sama, copy tidak
  mengasumsikan user baru; tombol nav disabled; recovery bekerja.

## 8. Wake Character Discarded

- Klik Character Discarded: baris langsung berlabel "Membuka…"
  (lebar baris tidak berubah, diamond tetap outline sampai hidup);
  menjadi Active hanya setelah webview siap. Character Active
  sebelumnya turun mengikuti cap (Warm bila slot tersedia, selain itu
  Suspended — dan info-bar menyebutnya, bukan diam-diam).
- Selama wake: permukaan chrome tenang, nama Character (Plus Jakarta
  Sans) + "Membuka <nama>…", bukan layar putih webview, nol spinner
  besar.
- Gagal wake (profil rusak / Fail-Closed): masuk §4 atau error
  full-area dengan penyebab + "Coba lagi" / "Kembali ke daftar";
  tidak ditandai Active, RAM tidak dikarang.
- Klik berulang saat wake tidak menggandakan proses; kontrol disabled
  dengan alasan terbaca.

## 9. WebView2 Runtime belum ada (LTSC 19044)

Full-area chrome view berbahasa visual v31 (DESIGN.md §6): copy/state
dari Lux, mekanisme NSIS `downloadBootstrapper` / `offlineInstaller`
dari Zen. Bukan dialog native, bukan error mentah, bukan layar putih.
Aksi terlihat: "Pasang WebView2 Runtime" dan "Tutup Lobby"; kegagalan
pasang kembali ke view yang sama dengan penyebab terbaca + "Coba lagi".

## 10. Kontras token v7 (WCAG AA, dihitung 2026-12-13)

Rasio terhadap chassis `#16130F` / canvas `#171410` / surface
`#1B1813`: `--ink1` 11.34/11.24/10.83, `--ink2` 8.75/8.68/8.36,
`--ink3` 7.20/7.14/6.88, `--ink4` 4.95/4.91/4.73, `--icon`
5.09/5.04/4.86, `--accent` 8.28/8.21/7.92, `--emerald` 5.13/5.09/4.91,
`--crimson` 6.91/6.85/6.60, `--plum-dim` 6.90/6.84/6.60,
`--accent-ink` di atas `--accent` 8.28. Semua token teks lulus AA
teks normal (≥4.5:1) di ketiga permukaan; tidak ada token `faint`
era lama. Label status tetap `--ink3` ke atas.

## 11. Addendum A1 — Konfirmasi kick slot Proton (full-area chrome view)

Judul: "Pindah slot Proton?"
Isi: "<Character A> sedang memakai slot Proton lewat <config aktif>. Mengaktifkan <config baru> untuk <Character B> akan menghentikan tunnel <Character A> dan mempause sesinya. Character lain tidak berubah." Bila slot dipakai bersama (refcount > 1), isi menyebut semua Character terdampak dengan nama, satu per baris.
Aksi: "Pindah slot ke <Character B>" dan "Batal" (fokus awal di Batal). Setelah pindah: feedback inline di status bar; Character yang kehilangan slot masuk Standby/Fail-Closed sesuai state-nya, tidak pernah diam-diam jatuh ke Direct.

## 12. Addendum A2 — Konfirmasi external link (full-area chrome view)

Judul: "Buka tautan di luar Lobby?"
Isi: "Tautan ini akan dibuka di browser sistem, di luar sesi dan jalur koneksi <Character> di Lobby." Di bawahnya URL lengkap sebagai readout mono yang bisa dibaca utuh (wrap, tidak dipotong diam-diam).
Aksi: "Buka di browser sistem", "Salin tautan", "Batal" (fokus awal di Batal). Tidak pernah terbuka otomatis; hanya dari klik eksplisit user di webview akun yang dicegat host.

## 13. Addendum A3 — Vault export (full-area chrome view)

Judul: "Ekspor vault"
Isi: "File vault berisi Character dan config proxy kamu, terkunci passphrase yang kamu tetapkan di sini. Siapa pun yang punya file dan passphrase-nya bisa membuka isinya."
Field: passphrase + ulangi passphrase, error inline crimson + teks bila tidak cocok/kosong. Aksi: "Ekspor vault" dan "Batal". Berhasil: feedback inline status bar menyebut nama file saja, tanpa path lengkap.

## 14. Addendum A4 — Vault import, konfirmasi ganti (full-area chrome view; error passphrase tetap §3)

Judul: "Impor vault ini?"
Isi: menyebut jumlah Character dan config di dalam file, lalu: "Vault yang sekarang hanya diganti setelah impor berhasil penuh. Bila gagal, vault sekarang tidak berubah."
Aksi: "Impor dan ganti" dan "Batal" (fokus awal di Batal).

## 15. Addendum A5 — WebView2 Runtime belum ada (full-area chrome view, melengkapi §9)

Judul: "WebView2 Runtime belum terpasang"
Isi: "Lobby membutuhkan Microsoft Edge WebView2 Runtime untuk membuka Character, dan runtime itu belum ada di Windows ini. Pasang sekali saja; Character dan config kamu tidak berubah."
Aksi: "Pasang WebView2 Runtime" dan "Tutup Lobby". Saat memasang: label tenang "Memasang WebView2 Runtime…" tanpa spinner besar, tombol nonaktif dengan alasan terbaca. Gagal: kembali ke view yang sama, penyebab terbaca satu baris + "Coba lagi" dan "Tutup Lobby". Bila tidak ada koneksi untuk bootstrapper: "Tidak ada koneksi untuk mengunduh runtime. Sambungkan internet, lalu coba lagi." — mekanisme downloadBootstrapper/offlineInstaller tetap wilayah Zen.
