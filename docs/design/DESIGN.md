---
name: Lobby
version: 7.1.0
status: Feunix-approved visual (v31) + Zen technical lock; Zen brief review selesai 2026-12-13, handoff resolved, PR1 menunggu greenlight Feunix
direction: Frosted Smoked Stone-Glass, dark, warm SAND on stone
surface: Lobby · Clean Test v31 (~/workspace/ts-spaces/lobby-clean/index.html)
tokens: tokens.css (single source of truth, same directory)
fonts:
  body: Plus Jakarta Sans 400/500/600 (tanpa 700, tanpa italic)
  mono: IBM Plex Mono 400 (readout only, tanpa italic)
layout:
  sidebar-width: 272px (fixed, no collapse)
  pagea-band-height: 26px above and below Page B (10px breathing + 16px Page B cut)
  moat: 11px cutout radius / 5px Layer 0 / 6px Paper B
---

# Lobby — Design System v7.1.0

7.1.0 (2026-12-16, Feunix design decision): Page B is cut 16px at the top and 16px at the bottom (the former 32px info-bar strip inside Page B, split equally). The web keeps its exact size and sits flush inside Page B; the celah above/below Page B widens equally and Page A's top/bottom edges thicken into 26px bands. Notifications/warnings live in the top Page A band, calm permanent status in the bottom band; the web never shifts when a notification appears or disappears. Left/right celah unchanged.

7.0.1 (2026-12-13, doc-only): geometri scrollbar §5 dikoreksi hasil review Zen, weight font dikunci tertulis, §7/§8 disesuaikan status handoff; nol perubahan visual, token, atau kontrak produksi.

Clean-room original untuk desktop workspace Windows (Tauri v2 + React 19 +
Tailwind v4, Go `netd` oleh Zen; target produksi Windows 10 LTSC build
19044). Dokumen ini ditulis ulang clean-slate 2026-12-13 mengikuti aturan
Zero-Sediment Feunix dan menggantikan v6.1.0 sepenuhnya: arah
`Lobby · Browser` (Onest, warm-neutral terang/gelap, bezel 6px) dan semua
arah lebih lama sudah dibuang dan tidak boleh dihidupkan lagi dari dokumen
lama mana pun. `EDGE-STATES.md` (spek state tepi v7) dan
`REVIEW-AND-HANDOFF.md` (paket review Zen) ditulis ulang clean-slate
mengikuti dokumen ini di hari yang sama; versi era v6.1.0 keduanya
sudah dibuang.

Permukaan acuan yang dibekukan: `Lobby · Clean Test` v31,
`~/workspace/ts-spaces/lobby-clean/index.html` (150.547 B, SHA256
`19e6699048fbc6de4b4a92404528558b3ec33789acff4e36176b9a87c3ff447a`,
publish byte-identical, `artifact.export` terverifikasi, `cmp` identik).
Visual v31 disetujui Feunix 2026-12-13. Kelayakan teknisnya dikunci
bersama Zen di Direct Character Mail thread
`4b6df5c0-7c36-4ce4-a89e-ca7f27295dcd` (resolved 2026-12-13, sepakat
100% tanpa lawan teknis). Urutan sumber kebenaran:
`tokens.css` (nilai) > dokumen ini (aturan) > Space v31 beku (rasa) >
screenshot QA produksi 100%/125%.

## 1. Larangan permanen

- Nol biru AI-slop: hue 220–270 dengan chroma > 0.005 dilarang; neutral
  produksi akromatik hangat (chroma <= 0.003). Nol neon, nol gradient
  dekoratif, eyebrow kicker, emoji ikon, panel/card/pill bertumpuk,
  bubble chat palsu sebagai chrome, watermark/atribusi AI.
- Nol shortcut/hotkey/`cmdk`/keycap badge di UI maupun copy. Semua aksi
  terlihat, klik langsung. Native saja: Tab, Enter, Space, Escape
  (+ Arrow di dalam dropdown/menu yang sedang terbuka).
- Ringan Intel N100 4C/4T RAM 7,7 GB: nol WebGL/shader/`backdrop-filter`,
  nol blur berat. Kedalaman dirasakan, tidak diteriakkan: matte tonal
  layering, hairline satin, contact shadow halus, recessed well,
  press `scale(0.985)` (0.98 ikon kompak, 0.96 navbtn) 65ms / release
  150ms. Nol bevel 2008, glossy gradient, emboss/engrave, rim gelap
  berat, `translateY(1px)` pressed-inset.
- Prototipe ditulis tangan oleh Lux; wajib inspeksi visual screenshot
  sendiri sebelum melapor selesai. Critic APPROVE bukan persetujuan
  gaya Feunix.
- Zero-Sediment: pivot/replace = rebuild dari nol; hapus kode/CSS/DOM/
  assertion mati; sediment sweep di akhir. "Tanya sebelum menghapus"
  hanya untuk aset eksternal/produksi.

## 2. Token, warna, tipografi

Semua nilai ada di `tokens.css`, diekstrak verbatim dari `:root` v31
(46 token) ditambah token geometri produksi di akhir file. Mengubah
nilai = ubah `tokens.css` + dokumen ini di sesi yang sama.

- Palet terkunci: chassis `#16130F`, canvas `#171410`, moat `#090806`,
  surface `#1B1813`, stone-slab `#191512`, accent SAND `#C6A88E`,
  champagne `#E4D8CA`, emerald `#4E9476` (hanya diamond online/latency,
  tidak pernah toggle), crimson `#D48A8F`, plum info-bar
  `#DFC8C9/#B49799/#C87D82`. Shadow selalu `rgba(4,3,2)`, tidak pernah
  `rgba(0,0,0)`. Rim-light tiga tier saja (`.04/.075/.11`).
- Material Frosted Smoked Stone-Glass: veil grain batu matte 128px
  (`body::after`, z-index 50, `pointer-events:none`, opacity 1.00,
  nol double-stacking), sheen diagonal + rim refraksi atas/kiri di
  Paper A/B/menu, nol `backdrop-filter`. Tepat 2 hairline sidebar
  tapered polos. `::selection` dan `:focus-visible` SAND, nol biru
  browser. Nol dot/pill bulat: status = micro-diamond 5px.
- `Plus Jakarta Sans` seluruh UI (13.5px/1.45, `tabular-nums`);
  tracking `-0.014em` judul/nama, `+0.06em` label uppercase kecil.
  `IBM Plex Mono` hanya readout URL/latency/RAM. Weight terkunci
  persis v31 beku: Plus Jakarta Sans 400/500/600 saja (700 tidak
  pernah ter-embed, teks 700 di-cap 600, jangan bundle), IBM Plex
  Mono 400 saja, nol italic di keduanya. Text-shadow espresso
  lembut wajib di heading/nama aktif dan label/status sesuai v31;
  nol di CTA gelap-di-atas-SAND dan paragraf body; nol emboss keras
  blur-0px.

## 3. Geometri & airspace map (kunci Lux+Zen)

Semua ukuran adalah **logical px**; host Per-Monitor V2, edge-snapping,
toleransi ±1 physical px pada scaling 125%. Dinilai di QA 100% dan 125%.

- Paper A full-bleed `#16130F`, sidebar fixed 272px menyatu dengannya.
  Moat konsentris: radius cutout 11px / Layer 0 `#090806` 5px semua
  sisi / Paper B `#171410` radius 6px, `overflow:hidden`, tepat satu
  layer interior. Terverifikasi 1920×1080, 1536×864, 1440×900, nol
  overflow. Baris Character 246×52px. Konten chrome dalam (Settings/
  Diagnostics/Add/Empty) terpusat max-width 800px; Paper B dan
  band Page A tetap full-width.
- **HWND WebView2 tidak pernah di-rounded-clip.** Ia di-inset di dalam
  frame Paper B sebesar token `--hwnd-frame-inset` (logical px di
  `tokens.css`; nilai awal = moat 5px, nilai final dikunci QA airspace
  Zen 100%/125%). WebView2 aktif selalu menggambar di atas HTML chrome;
  tidak ada overlay HTML yang menembusnya.
- Semua layar chrome & konfirmasi (Settings, Diagnostics, Add/Edit
  Character, Empty, kick slot Proton, external link, vault
  export/import, runtime WebView2 belum ada): full-area menggantikan
  viewport, webview `IsVisible=false`, nol resize/reflow, nol modal
  melayang/backdrop/dialog native.
- Menu/dropdown/tooltip Character tetap di dalam lebar sidebar 272px,
  origin-aware flip-up (170ms enter / 115ms exit, `pointer-events:none`
  seketika saat menutup, interruptible, nol teleport, oklusi 0px).
  Klik kanan membuka menu yang sama.

## 4. Notifikasi — aturan keras

- **Nol notifikasi/toast di sidebar 272px** (bertabrakan dengan menu
  bawah). QA menegakkan 0 elemen notifikasi di sidebar dan oklusi
  menu/band Page A 0px.
- Feedback rutin: crossfade inline di teks URL/status bar toolbar,
  pulih otomatis 2,5 detik; token generasi + timer disimpan/dibatalkan
  + pre-sync sebelum reveal — stale/ghost frame 0, tidak pernah flash
  "Switched to …" basi.
- Alert penting: band atas Page A 1 baris 26px di atas Page B yang
  **selalu ter-reserve** sehingga bounds WebView2 tidak pernah berubah.
  Saat kosong band menyatu dengan tepi atas Page A: tanpa teks,
  tanpa ikon, tanpa plum menyala. Alert Dyed Plum crossfade masuk di
  band yang sama (surface-first enter, text-first exit, crossfade
  ganti-alert 120ms, offset enter -3px). Maks 1 aksi terlihat. Copy
  terkunci: "Tunnel dropped · Session paused — direct traffic blocked",
  "Proton slot busy · Research waiting in standby".

## 5. Komponen

- **Sidebar rail**: brand header (logo SAND normal-O), toolbar
  `← → ↻` + URL/status bar read-only dengan slot feedback inline,
  daftar Character, `+ New Character`, dock bawah (Settings, Diagnostics,
  indikator `1A/2W`). Nav history nyata: stack maju/mundur dengan
  dedupe, truncasi forward, disabled auto-sync, pruning aman saat
  hapus, reload nyata; tombol nav disabled di Empty State.
- **Baris Character**: mount sekali, update ketat in-place (tidak
  pernah re-render `innerHTML` saat switch). Avatar tile 4px tidak
  bulat (headshot 80×80 WebP; monogram fallback), micro-diamond status
  5px, nama + meta. Hover/menu mengunci `.dots` opacity 1 dan `.ram`
  opacity 0 (overlap 0px). Satu accent bar SAND geser bersama 2×18px
  (180ms, opacity 0 di view non-Character). Nama panjang ellipsis;
  nama kosong/whitespace jatuh ke "New character"; nama duplikat
  diterima.
- **Tombol ikon** (`.navbtn`, `.dots`, `.infobar .x`, `.composer .tool`):
  border konstan `1px solid transparent` — hover hanya memudarkan
  border-color/elevation 150ms, tidak pernah pop 0px→1px (flicker
  terkonfirmasi Feunix, lebih parah di 125% DPI). Ikon nav 16×16
  viewBox pada 13px, stroke 1.4; disabled opacity 0.32.
- **Custom dropdown `.cselect`** (satu-satunya dropdown; `native_select`
  = 0): trigger radius 6px, stone-slab recessed, border 1px konstan
  (nol hover pop), well shadow, chevron SVG 12px rotate 180° 160ms;
  open/focus-visible border+ring SAND. Popover `position:fixed`
  ter-anchor rect trigger (z-42 di bawah veil grain z-50, flip-up dekat
  dasar Paper B, kliping 0px), smoked stone-glass, nol
  `backdrop-filter`, buka/tutup origin-aware 140ms, `visibility:hidden`
  saat tertutup (hiddenFocusable 0). Opsi radius 4px; terpilih wash
  SAND + micro-diamond 5×5px rata kanan, nol checkmark. Membuka
  menutup dropdown/menu lain; memilih mengupdate label + state nyata;
  klik-luar/Escape/ganti-view/scroll/resize menutup. **Hanya di chrome
  views** — tidak pernah melayang di atas WebView2 akun yang terlihat.
- **Switch**: ON = Warm SAND `rgba(198,168,142,.28)`, bukan hijau;
  knob `#E4D8CA`, simetri vertikal 0.0px, transisi unified 180ms.
- **Scrollbar**: chrome produksi = native `::-webkit-scrollbar`,
  track 9px Paper B / 8px sidebar, thumb visual 4px radius 2px,
  inset kanan 5px Paper B (4px sidebar), clearance atas/bawah 8px,
  `#3B342B`→`#564C3F`, fade 180ms, tersembunyi saat tidak overflow,
  bisa di-drag; overlay JS custom v31 hanya fallback roster sidebar.
  Geometri dinilai final di screenshot PR3 pada 100% dan 125%.
  Jangan pernah menghidupkan fallback `scrollbar-width:thin` —
  Chromium mengevaluasi `@supports selector(::-webkit-scrollbar)`
  sebagai false sehingga fallback itu mematikan semua styling
  `::-webkit-scrollbar` di Chromium 121+.

## 6. State matrix

- Tier memori terbaca sekilas + label teks, tidak pernah hanya warna:
  Active / Warm / Suspended / Discarded (diamond terisi emerald /
  outline / outline redup / crimson untuk bad). RAM `PrivateUsage`
  poll 5 detik; cap 1 Active + maks 2 Warm; demosi Warm-cap
  diberitahukan, tidak diam-diam.
- Routing per Character: WireGuard (Proton Free) / HTTP / SOCKS5 /
  Direct, aturan ketat 1 slot Proton Free. `Active Tunnel` vs
  `Standby` (idle, 0 traffic, latency `null`, nol health check latar)
  vs `Direct` vs `Fail-Closed` harus tidak mungkin tertukar; latency
  hanya untuk Active Tunnel. `Test Exit IP` hanya dari klik user.
  Mengaktifkan config Proton lain = konfirmasi full-area menyebut
  Character terdampak (refcount shared-slot) sebelum slot berpindah.
  Error tidak pernah diam-diam jatuh ke Direct dan tidak membocorkan
  detail kripto/kredensial di copy UI.
- Edge state adalah simulasi klik nyata di Diagnostics (First-run
  empty · Fail-closed · Wake from sleep · Update ready · Reset),
  termasuk: 0 Character / search tanpa hasil dengan Clear / 0 proxy
  pool; nama 34 karakter ellipsis; fail-closed dan wake-from-sleep
  recovery (Standby idle, 0 traffic, tanpa latency); updater banner
  terverifikasi minisign di chrome; hapus-semua → Empty State →
  recovery bekerja.
- **WebView2 Runtime belum ada** (LTSC 19044 tidak boleh diasumsikan
  terpasang): full-area chrome view berbahasa visual v31 — copy/state
  dari Lux, mekanisme installer NSIS `downloadBootstrapper` /
  `offlineInstaller` dari Zen. Bukan dialog native, bukan error mentah.
- View/menu tersembunyi `visibility:hidden`, hiddenFocusable 0.
  `prefers-reduced-motion` mematikan transform. Motion: durasi token
  `--dur-fast/med/slow` (.12/.15/.18s), easing `--ease-out`/`--ease-io`,
  interruptible; ganti Character nol jump.

## 7. Handoff & urutan implementasi (terkunci Lux+Zen 2026-12-13)

Format handoff yang diminta Zen dan disetujui Lux: dokumen naratif ini +
`tokens.css` single source of truth + component spec & state matrix
(§5–6) + airspace map (§3) + Space v31 beku + screenshot QA 100%/125%
dari build produksi.

Urutan implementasi terkunci PR1–PR5: (1) shell + token + airspace
(sidebar 272px, moat, inset HWND, strip info-bar ter-reserve) dinilai
dari screenshot 100%/125% sebelum fitur apa pun; (2) roster Character +
state tier/RAM in-place; (3) chrome views full-area + `.cselect` +
switch + scrollbar native; (4) routing state machine 1-slot Proton +
info-bar alert; (5) edge state + runtime-missing view + updater.
Batched PR visual QA Lux per tahap dengan temuan P0–P3; setiap P0/P1
nyata menjadi assertion permanen (ratchet). QA menegakkan: nol
notifikasi sidebar, oklusi 0px, nol hue biru 220–270, nol
shortcut/cmdk, `native_select` 0, `backdrop-filter` 0, kontras AA,
nol console error.

## 8. Ownership & gerbang persetujuan

Lux: dokumen ini, `tokens.css`, `docs/design/*`, prototipe tulisan
tangan, batched PR visual critique P0–P3. Zen: semua kode produksi
(`src/`, Rust, Go, CI, installer). Tanya Feunix dulu sebelum mengunci
nama publik/brand, publish aset eksternal, atau biaya berbayar.
Begitu spec final siap, Lux langsung membuka thread handoff
Character Mail ke engineer dan sync Ark Brain (`author: "lux"`,
`reviewed: false`) tanpa menunggu nudge tambahan (aturan Feunix
2026-12-13). Batasan diterima: pane kanan
terkompresi dan aksi hover-only tidak terjangkau di lebar ponsel
(prototipe desktop fixed-272px).
