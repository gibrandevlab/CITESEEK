![CiteSeek Banner](citeseek/static/assets/banner.png)

# CiteSeek

CiteSeek adalah aplikasi pencarian literatur ilmiah dan tanya-jawab dengan
sitasi. Pengguna mengajukan pertanyaan, aplikasi mencari paper dari beberapa
sumber terbuka, membaca PDF/abstrak, menjawab berdasarkan potongan teks, dan
menampilkan nomor halaman untuk setiap sitasi. Paper bisa disimpan ke koleksi,
diobrolkan, diekspor sitasinya, dan dibandingkan 2–8 sekaligus. Pencarian bisa
dilakukan dalam bahasa Indonesia maupun Inggris, hasilnya diurutkan menurut
kemiripan makna, dan setiap sitasi bisa dibuka langsung di halaman PDF yang
tepat dengan teks sumber yang ter-highlight.

**Stack:** Rust (`axum`, `sqlx`/SQLite embedded), shell desktop **Tauri 2**
(WebView2 di Windows, WKWebView di macOS), halaman HTML/CSS/JS statis dengan
viewer PDF.js (dibundel via resources desktop atau di-embed ke binary dengan
feature `embed-static`), ekstraksi PDF native (`lopdf`) dengan fallback Python
opsional, dan endpoint LLM/embedding kompatibel OpenAI.

## Fitur Utama

- **Pencarian 8 sumber, hasil bertahap.** OpenAlex, Crossref, Semantic Scholar,
  arXiv, PubMed, Europe PMC, dan DOAJ dipanggil paralel; UBSI e-Journal dicari
  dari indeks lokal hasil sinkronisasi OAI-PMH. Kartu hasil muncul begitu tiap
  sumber selesai; peringkat final baru disusun setelah penghitungan kemiripan
  selesai. Setiap kartu menampilkan badge **kemiripan %** dan badge bahasa
  (EN/ID), dan hasil bisa difilter **Semua / EN / ID**.
- **Pencarian lintas bahasa (EN + ID).** Pertanyaan diperluas menjadi varian
  bahasa Indonesia dan Inggris dalam satu panggilan LLM (`expand_queries`),
  lalu dikirim ke sumber yang sesuai. Bila LLM belum diatur atau gagal,
  pencarian tetap berjalan dengan query asli dan muncul indikator di UI.
  Peringkat lintas bahasa membutuhkan model embedding **multibahasa**
  (mis. `bge-m3`).
- **Peringkat dengan embedding abstrak.** Pada tahap pencarian, hanya metadata
  dan abstrak yang di-embed (Title + Abstract); PDF tidak diunduh. Embedding
  abstrak dan embedding potongan teks PDF dipisahkan (`is_abstract`).
- **Koleksi dengan folder workspace.** PDF baru disimpan ke
  `<workspace>/collections/<nama-koleksi>/<Tahun>_<PenulisPertama>_<JudulSingkat>.pdf`
  (default `Documents/CiteSeek/`, bisa diubah di **Pengaturan AI**). Database
  hanya menyimpan path relatif, sehingga folder bisa dipindah antar drive atau
  komputer. Nama koleksi/file disanitasi dan path di luar workspace ditolak.
  Database SQLite tetap berada di `DATA_DIR`, dan PDF lama di `data/pdfs`
  tetap dibaca seperti sebelumnya. Paper berbayar disimpan sebagai
  metadata + abstrak dengan tombol **Upload Local PDF**.
- **Chat koleksi dengan kartu peringkat.** Pertanyaan di-embed, lalu potongan
  teks PDF terdekat di koleksi aktif ditampilkan sebagai kartu **Rank #1, #2,
  ...** lengkap dengan skor, judul, halaman, dan cuplikan, serta tombol
  **Open in PDF (Page X)**.
- **Viewer PDF.js lokal dengan highlight.** PDF dibuka di PDF.js yang dibundel
  (tanpa CDN), loncat ke halaman yang dimaksud, dan teks sumber ditandai kuning
  lalu di-scroll ke tengah layar. Route PDF koleksi memvalidasi bahwa file
  berada di dalam workspace. Hanya satu viewer yang aktif pada satu waktu.
- **Riwayat sesi & panel Sumber.** Sidebar kiri di halaman Cari dan Chat
  menampilkan sesi pencarian dan obrolan yang bisa dibuka lagi tanpa mencari
  ulang (hasil, link, dan skor tersimpan sebagai snapshot). Sidebar kanan
  **Sumber** menampilkan judul dan persen kemiripan; klik untuk meluncur ke
  kartu yang dimaksud. Tautan langsung: `/?s=<id>` dan `/chat?s=<id>`.
- **Pengaturan lanjutan per provider.** Di tiap kartu provider ada bagian
  **Pengaturan lanjutan** (tertutup secara default). Embedding: ukuran batch,
  konkurensi, timeout, prefix query/passage, dan dimensi vektor (terdeteksi,
  hanya-baca). LLM: jumlah chunk chat (Top-K), batas konteks (token),
  `max_output_tokens`, temperature (dengan opsi tidak dikirim bagi model yang
  menolaknya), dan timeout. Kolom kosong berarti memakai nilai bawaan, yang
  sama dengan perilaku sebelumnya.
- **Konsistensi model embedding.** Setiap vektor mencatat model yang benar-benar
  dipakai pada request. Pencarian dan chat hanya membandingkan vektor dengan
  model dan dimensi yang sama; dokumen yang di-embed dengan model lain dilewati
  dengan peringatan agar di-embed ulang.
- **Server MCP headless (opsional).** Binary standalone yang sama dapat berjalan
  sebagai server Model Context Protocol lewat flag `--mcp` (transport stdio,
  tanpa membuka web UI, browser, atau port). Pencarian, koleksi, chat, riwayat,
  ekspor sitasi, dan pengaturan CiteSeek tersedia sebagai tool MCP untuk klien
  seperti Claude Desktop, VS Code, Cursor, atau agen lain. Lihat bagian
  **Server MCP (Opsional)** di bawah dan panduan lengkap di
  [`docs/mcp.md`](docs/mcp.md).

## Prasyarat

- **Pengguna Desktop (rekomendasi):** unduh installer dari halaman GitHub
  Releases sesuai OS. MySQL dan Python tidak diperlukan; database SQLite dan
  penyimpanan PDF dibuat otomatis di folder data per-user:
  - Windows: `%APPDATA%\CiteSeek`
  - macOS: `~/Library/Application Support/CiteSeek`
  - Linux: `~/.local/share/citeseek`
- **Windows:** WebView2 Runtime (biasanya sudah terpasang di Windows 10/11;
  installer NSIS menyertakan bootstrapper bila belum ada).
- **Pengembangan:** Rust stable + Cargo, serta `tauri-cli` v2 untuk build
  installer desktop.
- **AI Provider:** endpoint HTTP OpenAI-compatible untuk LLM dan embedding;
  embedding juga bisa dijalankan lokal di dalam proses (tanpa Ollama).

## Model AI: lokal atau cloud

LLM selalu dipanggil lewat endpoint HTTP yang kompatibel OpenAI. Embedding
bisa dipilih lewat `EMBED_PROVIDER`:

| Nilai | Arti |
| --- | --- |
| `native` | bge-m3 ONNX dijalankan lokal di dalam proses, tanpa Ollama. Backend inferensi ONNX disambungkan pada perubahan terpisah; sampai saat itu provider ini mengembalikan "belum tersedia". |
| `ollama` | Ollama lokal di `OLLAMA_BASE_URL` (default `http://localhost:11434`), model dari `EMBED_MODEL`. |
| `api` (default lama) | Pool `ai_providers` role embedding lalu fallback `.env` (`EMBED_BASE_URL`/`EMBED_API_KEY`/`EMBED_MODEL`). |

Model native **tidak ikut installer**. Unduh lewat menu pengaturan/endpoint
`POST /api/embedding/model/download` (sekitar 587 MB: ONNX `model_quantized.onnx`
dan `tokenizer.json` dari `Xenova/bge-m3` pada revision yang dipin, masuk ke
`dirs::data_dir()/CiteSeek/models/bge-m3/`), lalu aktifkan dengan
`POST /api/embedding/model/activate`. Unduhan bisa dijeda/dibatalkan dan
dilanjutkan (HTTP Range); ukuran dan SHA-256 setiap file dicocokkan sebelum
file diberi nama final.

- **Cloud:** isi `LLM_BASE_URL`/`LLM_API_KEY`/`LLM_MODEL` dan
  `EMBED_BASE_URL`/`EMBED_API_KEY`/`EMBED_MODEL` ke penyedia yang menyediakan
  endpoint `/chat/completions` dan `/embeddings` (mis. OpenRouter atau OpenAI).
  Pilih `EMBED_PROVIDER=api`. Tidak ada bagian aplikasi yang membutuhkan
  Ollama.
- **Lokal (opsional):** default embedding mengarah ke
  `http://localhost:11434/v1` dengan model `bge-m3`. Jalankan dengan:

  ```powershell
  ollama pull bge-m3
  ollama serve
  ```

  Biarkan `EMBED_BASE_URL=http://localhost:11434/v1` (default) dan atur
  `LLM_*` ke server OpenAI-compatible pilihan Anda, atau pilih
  `EMBED_PROVIDER=ollama`.

> **Catatan model embedding.** CiteSeek tidak memilihkan model: Anda yang
> menentukan provider, key, dan model. Pencarian lintas bahasa (Indonesia ↔
> Inggris) hanya bekerja baik bila model embedding mendukung banyak bahasa
> (mis. `bge-m3`). Setelah mengganti model embedding, dokumen yang sudah
> tersimpan perlu di-embed ulang; vektor dari model berbeda tidak dibandingkan.
> CiteSeek mencatat identitas index (provider, model, kuantisasi, revision,
> dimensi) dan menandai index "perlu rebuild" bila salah satunya berubah.
> Vektor dari identitas berbeda tidak dicampur diam-diam.
> Pada model lokal yang lambat (CPU), turunkan **ukuran batch** dan
> **konkurensi** lewat Pengaturan lanjutan bila terjadi timeout.

## Cara Menjalankan (Pengguna Umum)

### 1. Aplikasi Desktop Native (Rekomendasi)

Server lokal berjalan otomatis di `127.0.0.1` di latar belakang (berpindah ke
port kosong bila `8787` terpakai), tanpa membuka browser atau jendela console.
Aplikasi juga bersifat *single-instance* (membuka ulang shortcut akan
memfokuskan jendela yang sudah ada), dan menutup jendela ikut menghentikan
server dengan rapi.

- **Windows (Installer NSIS):**
  1. Unduh `CiteSeek_<versi>_x64-setup.exe` dari GitHub Releases.
  2. Jalankan installer (mode *per-user*, tidak wajib hak admin) lalu buka
     **CiteSeek** dari Start Menu.
  3. Untuk menghapus aplikasi, gunakan **Settings > Apps**; data pengguna di
     `%APPDATA%\CiteSeek` tetap aman secara default saat update maupun
     uninstall.
- **macOS (Apple Silicon):**
  1. Unduh `CiteSeek_<versi>_aarch64.dmg` dari GitHub Releases.
  2. Buka `.dmg` dan seret **CiteSeek.app** ke folder **Applications**.

### Upgrade ke Versi Baru (Data Tetap Aman)

Tidak perlu uninstall versi lama atau menghapus folder data. Cukup jalankan
installer/binary versi baru; aplikasi memakai folder data pengguna yang sama.

- **Windows:** `%APPDATA%\CiteSeek` berisi `citeseek.db`, folder `models/`, dan
  `backups/`. Installer NSIS memasang aplikasi ke `%LOCALAPPDATA%\CiteSeek`,
  terpisah dari data pengguna.
- **macOS:** `~/Library/Application Support/CiteSeek`.
- **Linux:** `~/.local/share/citeseek` (database) dan folder `models/` mengikuti
  data dir; `CITESEEK_MODELS_DIR`/`DATA_DIR` tetap dihormati.
- **Workspace PDF:** default di `Documents/CiteSeek` (bisa diubah di Pengaturan
  AI). Path-nya disimpan di database dan tidak diubah saat upgrade.
- **Konfigurasi AI, API key, provider, koleksi, dan riwayat** tersimpan di
  SQLite yang sama dan dipertahankan oleh migrasi.

Saat versi baru memiliki skema database yang lebih baru, CiteSeek:

1. membuat backup konsisten di `CiteSeek/backups/citeseek-v<versi>-<waktu>.db`
   sebelum migrasi (menyimpan 5 backup terakhir);
2. menjalankan migrasi SQLite secara bertahap dan aditif (`ALTER TABLE ADD
   COLUMN`, `CREATE TABLE/INDEX`, atau rebuild tabel yang menyalin data);
3. tidak menimpa file migrasi lama dan tidak mengganti database. Jika migrasi
   gagal, database dan backup tetap ada dan aplikasi berhenti dengan pesan
   error.

Untuk restore manual: tutup CiteSeek, ganti `citeseek.db` dengan file dari
`backups/`, lalu buka kembali aplikasi. Jangan menghapus folder data kecuali
Anda memang ingin reset total.

> **Catatan keamanan (build unsigned):** Rilis belum memakai *code signing*.
> Di Windows SmartScreen, klik **More info → Run anyway**; di macOS
> Gatekeeper, klik kanan **CiteSeek.app → Open** pada pemakaian pertama.

### 2. Binary Standalone / Mode Browser (Opsional)

Untuk menjalankan CiteSeek langsung lewat browser tanpa instalasi:

- **Windows:** `citeseek-v<versi>-windows-x64.exe`
- **Linux:** `citeseek-v<versi>-linux-x86_64`

Jalankan dengan flag `--browser` agar browser default terbuka otomatis:

```powershell
.\citeseek-v<versi>-windows-x64.exe --browser
```

Tanpa `--browser`, server hanya aktif di `http://127.0.0.1:8787` (atau port
kosong lain yang dicetak di console).

### 3. Setup Pertama Kali

Setelah aplikasi terbuka:

1. Buka menu **Pengaturan AI** di sidebar.
2. Tambahkan provider dan API Key di tab **Model LLM**, lalu provider embedding
   di tab **Model Embedding**.
3. Gunakan **Tes Koneksi** untuk memeriksa endpoint dan model.
4. (Opsional) Ubah **folder workspace** tempat PDF koleksi disimpan dan atur
   **Pengaturan lanjutan** per provider bila perlu.
5. Kembali ke halaman pencarian atau koleksi untuk mulai menggunakan CiteSeek.

### 4. Server MCP (Opsional)

CiteSeek dapat dipakai sebagai server MCP oleh klien yang mendukung
[Model Context Protocol](https://modelcontextprotocol.io/), sehingga pencarian
literatur, koleksi, chat, riwayat, dan ekspor sitasi bisa dipanggil langsung
dari agen AI. Mode ini berjalan *headless*: tidak membuka jendela, browser,
maupun port HTTP.

**Yang perlu disiapkan**

1. Unduh binary **standalone** dari GitHub Releases, bukan installer GUI:
   - Windows: `citeseek-v<versi>-windows-x64.exe`
   - Linux: `citeseek-v<versi>-linux-x86_64`
2. Letakkan binary di path tetap yang mudah diingat, misalnya
   `C:\Tools\CiteSeek\citeseek.exe` (Windows). Jangan gunakan `app.exe` atau
   binary di folder instalasi desktop sebagai entry point MCP.
3. (Opsional) Atur provider AI dan embedding terlebih dahulu di aplikasi
   desktop, agar database yang sama sudah berisi kredensial dan model.

**Konfigurasi klien MCP**

Contoh konfigurasi generik untuk klien dengan format `mcpServers` (Claude
Desktop, Cursor, VS Code Copilot, dan lainnya):

```json
{
  "mcpServers": {
    "citeseek": {
      "command": "C:\\Tools\\CiteSeek\\citeseek.exe",
      "args": ["--mcp"]
    }
  }
}
```

- Ganti `command` dengan path absolut binary standalone. Di JSON Windows,
  backslash harus ditulis dua kali (`\\`), atau gunakan garis miring biasa
  (`C:/Tools/CiteSeek/citeseek.exe`).
- Di macOS/Linux, arahkan `command` ke path binary, misalnya
  `/usr/local/bin/citeseek`.
- Server dijalankan otomatis oleh klien MCP lewat stdio. Untuk uji manual di
  terminal, jalankan `citeseek.exe --mcp`; proses akan menunggu perintah
  JSON-RPC dan berhenti saat input ditutup atau `Ctrl+C` ditekan.
- **Data CiteSeek** mengikuti folder data default OS
  (`%APPDATA%\CiteSeek` di Windows,
  `~/Library/Application Support/CiteSeek` di macOS,
  `~/.local/share/citeseek` di Linux), sama seperti aplikasi desktop. Jika
  memakai folder data lain, tambahkan:

  ```json
  "env": {
    "DATA_DIR": "D:\\CiteSeekData"
  }
  ```

  Di dalam objek `citeseek`, sejajar dengan `command` dan `args`.
- Setelah klien dijalankan ulang, panggil tool **`system.health`** untuk
  memastikan koneksi berjalan; hasil yang diharapkan adalah `{"status":"ok"}`.
  Tool CiteSeek muncul dengan nama `mcp__citeseek__*`, antara lain
  `search_start`, `jobs_get`, `collections_*`, `chat_start`, `sessions_*`,
  `export_citations`, dan `embedding_*`.

Contoh lokasi file konfigurasi untuk beberapa klien:

- **Claude Desktop (Windows):**
  `%APPDATA%\Claude\claude_desktop_config.json`
- **Claude Desktop (macOS):**
  `~/Library/Application Support/Claude/claude_desktop_config.json`
- **Claude Desktop (Linux):**
  `~/.config/Claude/claude_desktop_config.json`
- **VS Code:** `.mcp.json` di root workspace (format `mcpServers`), atau
  `.vscode/mcp.json` untuk format lama `servers`.

> **Catatan:** Server MCP dan aplikasi desktop berbagi file SQLite yang sama
> (`citeseek.db`). Hindari penulisan berat bersamaan dari keduanya; bila perlu,
> arahkan server MCP ke `DATA_DIR` terpisah. Mode `--mcp-http` belum tersedia;
> transport yang didukung hanya stdio. Detail tool, contoh konfigurasi per
> klien, dan cara menambah capability ada di [`docs/mcp.md`](docs/mcp.md).

## Konfigurasi Opsional

Provider utama dan kumpulan key disimpan di database lokal. `.env` tidak wajib;
variabel LLM/embedding lama hanya dipakai sebagai fallback jika belum ada
provider di database. Jangan commit `.env` yang berisi rahasia.

| Variabel | Keterangan |
| --- | --- |
| `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | Fallback LLM opsional. |
| `OPENROUTER_API_KEYS` | Fallback key LLM/embedding opsional, dipisah koma. |
| `EMBED_BASE_URL`, `EMBED_API_KEY`, `EMBED_MODEL` | Fallback embedding opsional. |
| `CONTACT_EMAIL` | Opsional. Email milik pengguna untuk `mailto`/User-Agent Crossref (polite pool) dan parameter `email` NCBI. Tidak dipakai OpenAlex. |
| `OPENALEX_API_KEY` | Opsional. Key gratis dari openalex.org; tanpa key budget harian kecil (~$0,10/hari). |
| `SEMANTIC_SCHOLAR_API_KEY` | Opsional. Dikirim lewat header `x-api-key`. Jeda minimal tetap 1 detik kecuali pengguna menyetel manual di Pengaturan. |
| `NCBI_API_KEY` | Opsional untuk PubMed (tanpa key ~2,5 permintaan/detik, dengan key 10/detik). |
| `DATA_DIR` | Override lokasi penyimpanan database, PDF, dan berkas (default mengikuti folder data OS). |
| `CITESEEK_MODELS_DIR` | Override lokasi model embedding native (default di samping database). |
| `CITESEEK_STATIC_DIR` | Pengembangan: override lokasi folder `static/` (mis. PDF.js) pada build tanpa `embed-static`. |
| `PYTHON_BIN` | Opsional, fallback ekstraksi PDF (`pymupdf4llm`); default `python3`. |
| `BIND_ADDR` | Alamat bind; default `127.0.0.1:8787`. |

**Base URL sumber (opsional, untuk mirror/pengujian)**

`OPENALEX_BASE_URL`, `CROSSREF_BASE_URL`, `SEMANTIC_SCHOLAR_BASE_URL`,
`ARXIV_BASE_URL`, `PUBMED_BASE_URL`, `EUROPE_PMC_BASE_URL`, `DOAJ_BASE_URL`.
Nilai default mengarah ke layanan publik masing-masing; tidak perlu diisi
kecuali ingin override.

## Pengembangan & Build

### Menjalankan Secara Lokal

```powershell
cd citeseek
cargo run -- --browser
```

Hapus flag `--browser` jika hanya ingin menyalakan server lokal tanpa membuka
tab browser. Halaman yang tersedia:

- `/` — cari paper (EN + ID), peringkat kemiripan, simpan ke koleksi, jawab
  dengan sitasi dan halaman. `/?s=<id>` membuka sesi pencarian tersimpan.
- `/koleksi` — simpan paper, unggah PDF, obrolan per koleksi, bandingkan.
- `/chat` — tanya-jawab dalam koleksi dengan kartu peringkat potongan teks dan
  viewer PDF.js (loncat halaman + highlight). `/chat?s=<id>` membuka sesi
  obrolan tersimpan.
- `/riwayat` — riwayat pencarian/obrolan, jalankan ulang, ekspor sitasi.
- `/pengaturan-ai` — provider LLM dan embedding, pengaturan lanjutan per
  provider, dan folder workspace PDF.

Ekspor sitasi tersedia dalam APA, IEEE, dan BibTeX; perbandingan paper
menghasilkan tabel dengan bukti halaman serta ekspor CSV/Markdown.

### Build Manual

```powershell
cd citeseek

# Standalone binary dengan aset static/ & PDF.js tertanam
cargo build --release --features embed-static

# Installer Desktop Windows (Tauri 2 + NSIS; aset lewat bundle.resources)
cargo install tauri-cli --version "^2"   # cukup sekali
cargo tauri build --bundles nsis
```

Output build installer tersimpan di
`citeseek\src-tauri\target\release\bundle\nsis\CiteSeek_<versi>_x64-setup.exe`.

### Rilis Per Versi (`release.ps1` & GitHub Actions)

Script `release.ps1` di root repo menyinkronkan versi di `citeseek/Cargo.toml`,
`citeseek/src-tauri/Cargo.toml`, dan `citeseek/src-tauri/tauri.conf.json`, lalu
mengumpulkan hasil build ke folder khusus `releases/v<versi>/` tanpa menimpa
versi sebelumnya:

```powershell
# Sinkron versi + build lokal Windows (standalone & installer)
.\release.ps1 -Version 1.2.0

# Pilih satu target saja
.\release.ps1 -Version 1.2.0 -Target installer
.\release.ps1 -Version 1.2.0 -Target standalone

# Sinkron versi saja untuk build lintas OS di GitHub Actions
.\release.ps1 -Version 1.2.0 -BumpOnly
git add -A
git commit -m "release: v1.2.0"
git tag v1.2.0
git push --follow-tags
```

Push tag `v*` memicu `.github/workflows/release.yml` untuk membangun artefak
lintas OS dan melampirkannya ke GitHub Release khusus tag tersebut:

```text
releases/v<versi>/
├─ CiteSeek_<versi>_x64-setup.exe       # Windows desktop installer (NSIS)
├─ citeseek-v<versi>-windows-x64.exe    # Windows standalone (embed-static)
├─ CiteSeek_<versi>_aarch64.dmg         # macOS desktop (Apple Silicon)
└─ citeseek-v<versi>-linux-x86_64       # Linux standalone
```

## Sumber paper

Pencarian menggabungkan hasil dari OpenAlex, Crossref, Semantic Scholar,
arXiv, PubMed, Europe PMC, DOAJ, dan UBSI e-Journal (indeks lokal OAI-PMH),
lalu melakukan deduplikasi, filter, dan rerank. Kegagalan satu sumber
dilaporkan sebagai peringatan; pencarian gagal hanya bila semua sumber gagal.
Bila satu sumber terkena masalah, sumber lain tetap berjalan dan hasil yang
sehat tetap ditampilkan (partial results).

Semua batas ada di satu berkas konfigurasi, `citeseek/src/source_config.rs`.
Default konservatif (di bawah batas resmi):

| Sumber | Batas default | Catatan |
| --- | --- | --- |
| OpenAlex | jeda 200 ms tanpa key; ~5 req/dtk dengan key gratis; `per_page` maks 100 | Key lewat `api_key`/`Authorization: Bearer`. Tanpa key budget harian kecil; 429/409/`key_not_activated` menghentikan panggilan sampai reset. Dengan key, endpoint `/rate-limit` dibaca untuk sisa budget. |
| Crossref | public pool: 5 req/dtk lookup DOI, 1 req/dtk query, concurrency 1; polite pool (`mailto`): 10 req/dtk DOI, 3 req/dtk query, concurrency 3 | Dua antrean terpisah (DOI vs query). Header `x-rate-limit-limit`, `x-rate-limit-interval`, `x-concurrency-limit` disesuaikan bila ada. |
| Semantic Scholar | jeda minimal 1 detik, concurrency 1 | Tanpa key memakai pool anonim bersama; 429 di-retry dengan backoff + `Retry-After`. Key opsional lewat `x-api-key`; jeda manual lebih cepat hanya untuk pengguna dengan key berbatas lebih tinggi. |
| arXiv | 1 request / 3 detik, 1 koneksi, tanpa burst | Host `export.arxiv.org`; cache hasil query yang sama; maks 30.000 hasil/query, potongan maks 2.000. |
| PubMed/NCBI | ~2,5 req/dtk tanpa key, 10 req/dtk dengan key | Mengirim `tool=CiteSeek` dan `email` bila pengguna mengisi email; key lewat parameter `api_key`. |
| Europe PMC | ~5 req/dtk dan 500 req/menit, `pageSize` maks 1000 | Paging dalam memakai `cursorMark`; `errCode` di body (HTTP 200) tetap diklasifikasikan sebagai error. |
| DOAJ | ~1,5 req/dtk, burst maks 5, `pageSize` maks 50 | API v4 (`/api/v4/search/articles/`); hasil per query dibatasi ~1.000 record. |

Aturan limiter: setiap sumber punya antrean FIFO sendiri (jarak minimum +
batas concurrency), `Retry-After` (detik atau tanggal HTTP) dihormati, backoff
eksponensial 1s/2s/4s/8s dengan jitter (maks 60 detik, maks 4 percobaan).
Error 400/401/403/404 tidak di-retry. Saat 429 laju diturunkan 50% lalu naik
perlahan setelah beberapa sukses. Setelah 5 kegagalan berturut-turut, circuit
breaker sumber terbuka selama 5 menit (atau sesuai `Retry-After`). Timeout
request 20 detik dan request tertunda dibatalkan saat pengguna menekan
**Batal**. Hasil query di-cache lokal di SQLite selama 24 jam agar pencarian
berulang tidak memakan kuota.

### API key & email opsional

Tidak ada API key atau email pribadi pengembang yang ditanam di kode/repo.
Semua field di halaman **Pengaturan → SUMBER DATA & LOG** disimpan hanya di
database lokal pengguna (folder data OS, masuk `.gitignore`) atau bisa diisi
lewat `.env` lokal. Alasannya:

- **OpenAlex**: API sekarang membutuhkan key gratis untuk budget harian yang
  layak (~$0,10/hari tanpa key, ~$1/hari dengan key). Tanpa key aplikasi
  berjalan lebih lambat dan berhenti memanggil OpenAlex sampai reset bila
  kuota habis. Buat key gratis di <https://openalex.org>, salin, lalu tempel di
  Pengaturan. Parameter email/`mailto` tidak lagi menaikkan batas OpenAlex.
- **Semantic Scholar**: key opsional; tanpa key request masuk pool anonim yang
  dipakai bersama semua pengguna di dunia sehingga 429 sering terjadi.
- **Crossref/NCBI**: email hanya untuk polite pool/kebijakan penggunaan; tidak
  wajib. Tanpa email, Crossref memakai public pool yang lebih lambat.

### Error log & notifikasi

- Log error lokal ada di `<folder data>/logs/sources.log`, satu baris JSON per
  kejadian (timestamp ISO, sumber, endpoint tanpa query, tipe error, status
  HTTP, jumlah retry, durasi, request id). Rotasi 5 berkas × 1 MB.
- Nilai `api_key`, `token`, header `Authorization`, dan email pengguna selalu
  diredaksi sebelum ditulis. Tombol **Salin/Ekspor log** di Pengaturan
  menghasilkan teks yang sudah diredaksi untuk dilampirkan ke GitHub issue.
- Level DEBUG/INFO hanya ditulis bila opsi **Log verbose** aktif; WARN/ERROR
  selalu ditulis. Tidak ada telemetry: tidak ada data yang dikirim ke server
  luar.
- Error rutin ditampilkan sebagai toast non-blocking, satu notifikasi per
  (sumber, tipe error) dengan cooldown 5 menit; beberapa sumber yang dibatasi
  digabung menjadi satu pesan. Indikator status per sumber (hijau = normal,
  kuning = dibatasi/menunggu, merah = gagal/cooldown, abu-abu = nonaktif) dan
  jumlah hasil per sumber tampil di halaman pencarian.
arXiv ditandai sebagai preprint. Gunakan hasil sesuai lisensi/ketentuan
attribution masing-masing sumber (metadata dan abstrak tetap milik penyedia
dan penerbit aslinya).

## Arsitektur

```mermaid
flowchart LR
  UI[Tauri 2 WebView / Browser: /, /chat, /koleksi, /riwayat] --> A[axum API + static/PDF.js]
  A --> J[(SQLite embedded: jobs)]
  J --> B[Perluasan query EN + ID<br/>fallback: query asli]
  B --> S[Search paralel: OpenAlex/Crossref/S2/arXiv/PubMed/Europe PMC/DOAJ<br/>+ UBSI e-Journal (indeks lokal OAI-PMH)]
  S --> D[Dedupe, filter, rerank embedding abstrak<br/>badge kemiripan + bahasa]
  D --> I[Ingestion: unduh PDF / abstrak]
  I --> W[(Workspace: collections/koleksi/*.pdf<br/>path relatif di SQLite)]
  I --> C[Ekstraksi PDF native: lopdf<br/>fallback opsional: Python pymupdf4llm]
  C --> E[Embeddings bge-m3 / OpenAI-compatible]
  E --> V[(SQLite embedded: papers, chunks, vectors)]
  V --> R[Retrieval per halaman]
  R --> Q[LLM answer + validasi sitasi/halaman]
  Q --> UI
  UI --> P[PDF.js lokal: loncat halaman + highlight]
  A --> X[Koleksi, riwayat, ekspor sitasi, perbandingan]
  X --> V
```

Alur singkat: job pencarian disimpan di SQLite lokal; sumber paper dipanggil,
hasil dideduplikasi dan difilter; paper populer bisa di-prefilter dengan
embedding; PDF diunduh/diunggah lalu dikonversi menjadi chunk per halaman
(secara native lewat `lopdf`, dengan fallback Python opsional) dan di-embed;
pertanyaan mengambil chunk mirip, LLM menyusun jawaban, dan sitasi divalidasi
ke halaman chunk yang benar. Semua teks dari luar/model dirender dengan
`textContent`.

Embedding dipakai dalam dua tahap yang terpisah: (1) **Pencarian** mem-embed
Title + Abstract hasil untuk meranking relevansi terhadap pertanyaan, dan
(2) **Chat koleksi** mem-embed potongan teks penuh dari PDF (Markdown per
halaman dengan penanda halaman) untuk mengambil kutipan yang tepat. Sesi
pencarian dan obrolan disimpan sebagai snapshot di SQLite sehingga bisa
dibuka kembali tanpa memanggil sumber, embedding, atau LLM lagi.

## Tes

```powershell
cd citeseek
cargo test
cargo clippy --all-targets -- -D warnings
```

Tes tidak memakai jaringan/API sungguhan: LLM, embedding, sumber paper, unduhan,
dan konverter di-mock, dengan database SQLite lokal (tanpa memerlukan MySQL).

## Batasan yang diketahui

- Paper berbayar umumnya hanya menyediakan abstrak; tanpa mengunggah PDF,
  isinya tidak bisa dikutip per halaman. Paper yang hanya abstrak ditandai
  jelas.
- Tidak ada OCR: PDF hasil scan tidak terbaca.
- Tabel, rumus, dan tata letak kompleks bisa terkonversi kurang rapi pada
  ekstraksi native maupun fallback `pymupdf4llm`.
- Build rilis belum di-sign (*code signing*), sehingga OS menampilkan
  peringatan SmartScreen (Windows) atau Gatekeeper (macOS) pada pemakaian
  pertama.
- Ketersediaan dan batas laju bergantung pada layanan pihak ketiga; tanpa
  `CONTACT_EMAIL` sebagian sumber membatasi laju lebih ketat.
- Hasil arXiv adalah preprint dan bisa berbeda dari versi terbit.
- Pencarian lintas bahasa bergantung pada model embedding multibahasa yang Anda
  pasang. Cakupan sumber berbahasa Indonesia masih terbatas.
- Persen kemiripan adalah skor cosine antar vektor dan tidak terkalibrasi antar
  model: gunakan untuk membandingkan urutan, bukan sebagai nilai absolut.
- Mengganti model embedding membuat dokumen lama perlu di-embed ulang.
- Highlight di viewer PDF mencocokkan teks pada text layer PDF.js dan bisa
  kurang akurat pada tata letak dua kolom, tabel, atau rumus yang kompleks.
- Mode MCP hanya tersedia lewat transport stdio pada binary standalone;
  `--mcp-http` belum diimplementasikan. Server MCP dan GUI berbagi database
  SQLite yang sama sehingga penulisan berat bersamaan dapat memunculkan
  `database is locked` (tidak merusak data).

## Lisensi & Atribusi

CiteSeek © 2026 Afwan Gibran (gibrandevlab), dilisensikan di bawah
**GNU Affero General Public License v3.0 (AGPL-3.0)**. Teks lisensi lengkap
ada di [`LICENSE`](LICENSE), dan pemberitahuan hak cipta serta atribusi ada di
[`NOTICE`](NOTICE).

Viewer PDF menggunakan [Mozilla PDF.js](https://github.com/mozilla/pdf.js)
(Apache-2.0).

AGPL-3.0 mewajibkan siapa pun yang mendistribusikan atau menyediakan versi
modifikasi CiteSeek sebagai layanan jaringan untuk menawarkan kode sumber
yang sesuai kepada pengguna layanan tersebut.
