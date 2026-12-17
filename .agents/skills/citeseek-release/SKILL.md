---
name: citeseek-release
description: >-
  Panduan rilis CiteSeek: menaikkan versi (mis. 1.2.0 -> 1.2.1) memakai
  release.ps1, memverifikasi tiga file versi, memperbarui index.html menjadi
  tiga tombol unduh (Windows/macOS/Linux), commit, membuat tag annotated v*,
  push, lalu memeriksa workflow "Desktop release" di GitHub Actions. Pakai saat
  user meminta bump versi, rilis baru, tag v*, memperbarui tombol unduh landing
  page, atau saat workflow rilis gagal di checkout/pengecekan versi.
---

# CiteSeek Release

## Overview

Skill ini mendokumentasikan cara resmi menaikkan versi CiteSeek (contoh:
`1.2.0` -> `1.2.1`), membuat tag `v1.2.1`, memicu CI, dan memverifikasi hasilnya.
Sumber kebenaran versi ada di **tiga file** dan tag rilis harus cocok dengan
ketiganya. Build lintas OS (Windows installer + standalone, macOS DMG, Linux
binary) ditangani `.github/workflows/release.yml` saat tag `v*` di-push.

Salinan kanonis skill ini ada di `.agents/skills/citeseek-release/SKILL.md`;
mirrornya di `.claude/skills/citeseek-release/SKILL.md` harus identik.

## Dependencies

Tidak ada skill lain yang wajib. Yang dibutuhkan: Git, PowerShell (`release.ps1`
adalah script PowerShell), akses ke remote GitHub, dan akses ke halaman/API
GitHub Actions untuk verifikasi.

## Struktur Repo & Rilis

```text
<repo-root>/
├─ .github/workflows/release.yml   # CI "Desktop release" (trigger: tag v* + workflow_dispatch)
├─ citeseek/
│  ├─ Cargo.toml                   # version = "X.Y.Z"         <- sumber versi #1
│  ├─ src-tauri/Cargo.toml         # version = "X.Y.Z"         <- sumber versi #2
│  └─ src-tauri/tauri.conf.json    # "version": "X.Y.Z"        <- sumber versi #3
├─ release.ps1                     # bump versi + build lokal Windows (opsional)
├─ index.html                      # landing page; wajib 3 tombol unduh (Win/macOS/Linux)
├─ README.md, SPEC.md, NOTES_CITESEEK.md
└─ releases/vX.Y.Z/                # hasil build; di-gitignore, jangan di-commit
```

Alur rilis normal: `release.ps1 -BumpOnly` -> commit -> tag annotated
`vX.Y.Z` -> push branch & tag -> CI membangun dan melampirkan artefak ke
GitHub Release untuk tag tersebut.

Struktur job di `.github/workflows/release.yml`:

```text
resolve            # cek tag v<versi> cocok dengan 3 file versi; set output version/folder
├─ windows         # standalone exe (embed-static) + installer NSIS
├─ macos           # DMG (Apple Silicon)
├─ linux           # standalone binary x86_64
└─ release         # needs semua di atas; gabung artefak -> GitHub Release v<versi>
```

Artefak yang diharapkan di `releases/v<versi>/`:

```text
CiteSeek_<versi>_x64-setup.exe       # Windows installer (NSIS)
citeseek-v<versi>-windows-x64.exe    # Windows standalone (embed-static)
CiteSeek_<versi>_aarch64.dmg         # macOS DMG
citeseek-v<versi>-linux-x86_64       # Linux standalone
```

## Sumber Versi (Wajib Sinkron)

| File | Pola yang diubah `release.ps1` |
| --- | --- |
| `citeseek/Cargo.toml` | kemunculan pertama `^version = "..."` (section `[package]`) |
| `citeseek/src-tauri/Cargo.toml` | kemunculan pertama `^version = "..."` |
| `citeseek/src-tauri/tauri.conf.json` | kemunculan pertama `"version": "..."` |

Job `resolve` membaca ketiganya dan **gagal** bila tag `v<versi>` tidak cocok
(pesan `::error::Versi tag v... tidak cocok dengan ...`). `v` tidak ikut ditulis
ke file versi. `Cargo.lock` tidak ikut diverifikasi; biarkan Cargo memperbaruinya
sendiri saat build, jangan diedit manual.

## Quick Start (bump ke 1.2.1)

Jalankan dari root repo, PowerShell:

```powershell
# 0) Pastikan kondisi awal & tag belum ada di remote
git status --short
git fetch origin --tags
git ls-remote --tags origin refs/tags/v1.2.1   # harus kosong

# 1) Sinkronkan versi ke 1.2.1 (tanpa build)
.\release.ps1 -Version 1.2.1 -BumpOnly

# 2) Verifikasi lalu commit
git diff -- citeseek/Cargo.toml citeseek/src-tauri/Cargo.toml citeseek/src-tauri/tauri.conf.json

# 3) Perbarui index.html: 3 tombol unduh (Windows, macOS, Linux) untuk v1.2.1
#    (lihat bagian "Perbarui index.html" di bawah), lalu commit
git add citeseek/Cargo.toml citeseek/src-tauri/Cargo.toml citeseek/src-tauri/tauri.conf.json index.html
git commit -m "release: v1.2.1"

# 4) Tag annotated, push branch lalu tag
git tag -a v1.2.1 -m "release: v1.2.1"
git push origin <branch-aktif>
git push origin v1.2.1
```

Tag `v1.2.1` yang di-push memicu workflow `Desktop release`.

## Workflow

### 1. Precondition & cek tag

- Pastikan berada di root repo (mis. `C:\docker\www\citaseek`).
- `git status --short`: pahami perubahan yang ada. Jangan commitsweep perubahan
  tak terkait (mis. `README.md` yang sudah modified) ke commit rilis.
- `git fetch origin --tags`.
- Cek tag belum ada di remote:
  `git ls-remote --tags origin refs/tags/v1.2.1` -> output harus kosong.
- Jangan memakai ulang tag yang sudah pernah di-push/rilis; naikkan ke versi
  berikutnya. `release.ps1` menerima `1.2.1` maupun `v1.2.1`.

### 2. Bump versi

```powershell
.\release.ps1 -Version 1.2.1 -BumpOnly
```

- `-BumpOnly` hanya mengubah 3 file versi; build diserahkan ke CI.
- Tanpa `-BumpOnly` script juga membangun artefak Windows lokal ke
  `releases\v<versi>\` (butuh Rust + `tauri-cli`).
- Script menulis ulang file sebagai UTF-8 tanpa BOM dan hanya mengubah kemunculan
  pertama versi di tiap file.

### 3. Verifikasi perubahan

```powershell
git diff -- citeseek/Cargo.toml citeseek/src-tauri/Cargo.toml citeseek/src-tauri/tauri.conf.json
```

- Ketiga file harus menunjukkan `1.2.1`; tidak ada perubahan lain dari script.
- Jika ada file lain berubah, selidiki sebelum commit.

### 4. Perbarui index.html (3 tombol unduh)

`index.html` di root repo adalah landing page. Kondisi lama hanya punya **1
tombol unduh** (Windows) di `.hero-cta`. Setiap rilis, ubah menjadi **3 tombol
unduh** (Windows, macOS, Linux) dan sinkronkan semua versi/href ke tag baru.

- Ganti tombol Windows tunggal di `.hero-cta` dengan tiga tombol berikut (ganti
  `1.2.1`/`v1.2.1` dengan versi rilis yang sedang dibuat):

  ```html
  <div class="hero-cta">
    <a class="pill-btn pill-solid js-download-trigger"
       href="https://github.com/gibrandevlab/CITESEEK/releases/download/v1.2.1/CiteSeek_1.2.1_x64-setup.exe">
      Download untuk Windows (v1.2.1)
    </a>
    <a class="pill-btn pill-solid"
       href="https://github.com/gibrandevlab/CITESEEK/releases/download/v1.2.1/CiteSeek_1.2.1_aarch64.dmg">
      Download untuk macOS (v1.2.1)
    </a>
    <a class="pill-btn pill-ghost"
       href="https://github.com/gibrandevlab/CITESEEK/releases/download/v1.2.1/citeseek-v1.2.1-linux-x86_64">
      Download untuk Linux (v1.2.1)
    </a>
    <a class="pill-btn pill-ghost" href="https://github.com/gibrandevlab/CITESEEK">
      Source Code
    </a>
  </div>
  ```

  Nama artefak mengikuti output CI: tombol Windows memakai installer NSIS
  `CiteSeek_<versi>_x64-setup.exe` (standalone `citeseek-v<versi>-windows-x64.exe`
  tetap tersedia di halaman release), macOS `CiteSeek_<versi>_aarch64.dmg`, dan
  Linux `citeseek-v<versi>-linux-x86_64`.

- `header .nav-actions`: perbarui pill `Unduh v<versi> ↗` ke versi & href baru
  (boleh tetap satu pintasan Windows/halaman releases; tombol 3 OS ada di hero).
- Modal `.dl-backdrop`: badge `Mengunduh CiteSeek v<versi> · Windows x64` dan
  link `.dl-retry` harus memakai versi baru (Windows exe). Modal panduan ini
  khusus Windows: **hanya** tombol Windows yang boleh memakai class
  `.js-download-trigger`; jangan pasang di tombol macOS/Linux.
- Verifikasi:

  ```powershell
  Select-String -Path index.html -Pattern 'releases/download/v'
  Select-String -Path index.html -Pattern 'v1\.1\.1'   # ganti dgn versi lama; harus kosong
  ```

  Hasil pola pertama harus memuat tiga href OS berbeda (Windows `.exe`, macOS
  `.dmg`, Linux tanpa ekstensi) untuk tag versi baru. Pertahankan `index.html`
  sebagai UTF-8.

### 5. Commit

```powershell
git add citeseek/Cargo.toml citeseek/src-tauri/Cargo.toml citeseek/src-tauri/tauri.conf.json index.html
git commit -m "release: v1.2.1"
```

Hindari `git add -A` (saran default `release.ps1`) karena bisa ikut menyeret
perubahan yang tidak terkait.

### 6. Tag dan push

```powershell
git tag -a v1.2.1 -m "release: v1.2.1"
git push origin <branch-aktif>
git push origin v1.2.1
```

- Gunakan **annotated tag** (`-a`) agar konsisten dengan `v1.2.0`.
- Push branch dan tag terpisah; `git push origin v1.2.1` selalu bekerja, sedangkan
  `git push --follow-tags` hanya mendorong tag annotated.
- Tag harus sama persis dengan versi tiga file: `v1.2.1` <-> `1.2.1`.

### 7. Verifikasi CI

- Buka GitHub Actions repo, workflow `Desktop release`, run yang dipicu
  `push` tag `v1.2.1` (head branch `v1.2.1`).
- `resolve` harus **success** (sekaligus membuktikan pengecekan versi lolos).
- `windows`, `macos`, `linux` harus **success**, lalu job `release`.
- Run dianggap selesai sukses bila job `release` sukses dan GitHub Release
  `v1.2.1` berisi keempat artefak di atas.
- Warning `Node.js 20 is deprecated` bukan penyebab gagal.
- Tanpa `gh` CLI, status bisa dicek lewat UI Actions atau GitHub API
  (`/repos/<owner>/<repo>/actions/runs`; rate limit anonim 60/jam).

### 8. Hanya jika user eksplisit minta memindahkan tag

```powershell
git tag -fa v1.2.1 -m "release: v1.2.1"
git push origin v1.2.1 --force
```

- Hanya untuk tag yang belum punya GitHub Release/aset yang dipublikasikan.
- Force-push tag memicu ulang workflow dan menimpa tag remote.
- Untuk rilis baru normal, buat tag versi baru; jangan pindahkan tag lama.

## Common Mistakes

1. **Downgrade `actions/checkout` ke v4/v5.** Repo ini memakai object format
   **SHA-256** (hash 64 hex; `.git/config` memuat `extensions.objectFormat=sha256`).
   `actions/checkout` v4/v5 menjalankan `git init` SHA-1 lalu fetch, gagal dengan
   `fatal: mismatched algorithms: client sha1; server sha256`. Semua `uses:
   actions/checkout@...` di `.github/workflows/release.yml` harus **v6.0.3 atau
   lebih baru** (sekarang `@v7`).

2. **Menghapus `with: ref: ${{ github.ref }}`.** Saat push tag, checkout tanpa
   `ref` meminta SHA commit mentah (`+<sha>:refs/tags/v...`) dan GitHub menolak
   dengan `couldn't find remote ref <sha>`. Dengan `ref: ${{ github.ref }}`,
   fetch memakai `+refs/tags/v1.2.1:refs/tags/v1.2.1`. Input ini juga aman untuk
   `workflow_dispatch` (berisi branch yang dipilih).

3. **Tag tidak cocok dengan file versi.** Job `resolve` gagal bila
   `tag v<versi>` != versi di salah satu dari tiga file. Jangan bump sebagian
   file, dan jangan tag `v1.2.1` sementara file masih `1.2.0`.

4. **`--features embed-static` di installer Tauri.** Installer NSIS memakai
   `bundle.resources` untuk folder `static/`, jadi jalankan
   `cargo tauri build --bundles nsis` tanpa `embed-static`. Feature itu hanya
   untuk standalone exe (`cargo build --release --features embed-static`).

5. **Commit artefak / mengubah `Cargo.lock` manual.** `releases/` ada di
   `.gitignore`; artefak dibuat CI. `Cargo.lock` akan diperbarui Cargo saat build.

6. **Melepas gate `winres` di `citeseek/build.rs`.** Build Tauri Windows
   menggabungkan `citeseek` sebagai dependency yang resource-nya sudah
   disediakan `tauri-winres` (`src-tauri/build.rs`). Jika `winres` ikut jalan,
   linker gagal `CVTRES : fatal error CVT1100: duplicate resource. type:VERSION`
   dan `LNK1123`. Pertahankan gate `CARGO_FEATURE_EMBED_STATIC`: resource
   Windows (ikon + version info) hanya disematkan untuk standalone
   (`cargo build --release --features embed-static`), bukan untuk
   `cargo tauri build --bundles nsis`.

## Catatan Lain

- `workflow_dispatch` mengambil versi dari `tauri.conf.json` (tanpa cek tag) dan
  membuat release untuk tag `v<versi>`; untuk rilis resmi tetap gunakan push tag.
- `README.md` memakai `1.2.0` sebagai contoh perintah; itu bukan sumber versi dan
  tidak wajib diubah saat bump.
- `release.ps1` tidak memperbarui `index.html`; langkah 4 dijalankan manual.
- `release.ps1` tidak pernah auto-commit, tag, atau push; langkah git selalu
  dijalankan manual.
