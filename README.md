# CiteSeek

CiteSeek adalah aplikasi pencarian literatur ilmiah dan tanya-jawab dengan
sitasi. Pengguna mengajukan pertanyaan, aplikasi mencari paper dari beberapa
sumber terbuka, membaca PDF/abstrak, menjawab berdasarkan potongan teks, dan
menampilkan nomor halaman untuk setiap sitasi. Paper bisa disimpan ke koleksi,
diobrolkan, diekspor sitasinya, dan dibandingkan 2-8 sekaligus.

Stack: Rust (axum, sqlx/MySQL 8), halaman HTML statis, Python untuk konversi
PDF, dan server LLM/embedding yang kompatibel OpenAI (mis. Ollama).

## Prasyarat

- Rust (stable) + Cargo.
- MySQL 8. Buat database `citeseek` dan `citeseek_test` sekali dengan
  [`citeseek/sql/create_databases.sql`](citeseek/sql/create_databases.sql):

  ```powershell
  docker exec -i dev_mysql mysql -uroot -p < citeseek/sql/create_databases.sql
  ```

  Aplikasi tidak membuat database; ia membuat tabel sendiri saat mulai.
- Python 3 untuk konversi PDF ke Markdown per halaman.

## Setup Python

```powershell
cd citeseek
python -m venv .venv
.\.venv\Scripts\Activate.ps1
pip install -r requirements.txt
```

`requirements.txt` memuat `pymupdf4llm==2.2`. Aplikasi memanggil
`scripts/pdf_to_md.py` lewat proses Python; atur `PYTHON_BIN` bila interpreter
bukan `python3` (di Windows, arahkan ke `.venv\Scripts\python.exe`).

**Lisensi:** `pymupdf4llm` berlisensi **AGPL**. Artinya jika CiteSeek (atau
layanan yang membungkusnya) didistribusikan atau disediakan sebagai layanan
jaringan, kode sumber bagian yang terhubung dengan PyMuPDF beserta modifikasinya
perlu tersedia sesuai AGPL. Untuk penggunaan internal/pribadi kewajiban ini
lebih ringan, tetapi tetap ketahui batasannya sebelum mendistribusikan produk.

## Model AI: lokal atau cloud

CiteSeek **tidak menjalankan model AI di dalam proses**. LLM dan embedding
hanya dipanggil lewat endpoint HTTP yang kompatibel OpenAI. Karena itu AI
lokal (Ollama) **tidak wajib** kecuali Anda memang ingin menjalankan model
sendiri.

- **Cloud:** isi `LLM_BASE_URL`/`LLM_API_KEY`/`LLM_MODEL` dan
  `EMBED_BASE_URL`/`EMBED_API_KEY`/`EMBED_MODEL` ke penyedia yang menyediakan
  endpoint `/chat/completions` dan `/embeddings` (mis. OpenRouter atau OpenAI).
  Tidak ada bagian aplikasi yang membutuhkan Ollama.
- **Lokal (opsional):** default embedding mengarah ke
  `http://localhost:11434/v1` dengan model `bge-m3`. Jalankan dengan:

  ```powershell
  ollama pull bge-m3
  ollama serve
  ```

  Biarkan `EMBED_BASE_URL=http://localhost:11434/v1` (default) dan atur
  `LLM_*` ke server OpenAI-compatible pilihan Anda.

## Konfigurasi

Salin `citeseek/.env.example` menjadi `citeseek/.env`, lalu isi. Aplikasi
menolak start tanpa `DATABASE_URL`. Jangan commit `.env` berisi rahasia.

**Inti**

| Variabel | Keterangan |
| --- | --- |
| `DATABASE_URL` | Wajib. Koneksi MySQL ke database `citeseek`. |
| `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | Server LLM kompatibel OpenAI. |
| `OPENROUTER_API_KEYS` | Opsional, daftar key dipisah koma untuk rotasi; menggantikan key tunggal LLM/embedding. |
| `EMBED_BASE_URL`, `EMBED_API_KEY`, `EMBED_MODEL` | Embedding; default `http://localhost:11434/v1`, `bge-m3`. |
| `CONTACT_EMAIL` | Email kontak untuk parameter polite-pool Crossref (`mailto`). |
| `OPENALEX_API_KEY` | Opsional. |
| `SEMANTIC_SCHOLAR_API_KEY` | Opsional; tanpa key laju dibatasi lebih ketat. |
| `NCBI_API_KEY` | Opsional untuk PubMed (tanpa key 3 permintaan/detik, dengan key 10/detik). |
| `DATA_DIR` | Penyimpanan PDF dan berkas; default `data`. |
| `PYTHON_BIN` | Interpreter untuk `scripts/pdf_to_md.py`; default `python3`. |
| `BIND_ADDR` | Alamat bind; default `127.0.0.1:8000`. |

**Base URL sumber (opsional, untuk mirror/pengujian)**

`OPENALEX_BASE_URL`, `CROSSREF_BASE_URL`, `SEMANTIC_SCHOLAR_BASE_URL`,
`ARXIV_BASE_URL`, `PUBMED_BASE_URL`, `EUROPE_PMC_BASE_URL`, `DOAJ_BASE_URL`.
Nilai default mengarah ke layanan publik masing-masing; tidak perlu diisi
kecuali ingin override.

## Menjalankan

```powershell
cd citeseek
cargo run
```

Buka `http://127.0.0.1:8000`. Halaman:

- `/` — cari paper, salin PDF/abstrak, jawab dengan sitasi dan halaman.
- `/koleksi` — simpan paper, unggah PDF, obrolan per koleksi, bandingkan.
- `/chat` — tanya-jawab dalam koleksi dengan panel kutipan PDF.js.
- `/riwayat` — riwayat pencarian/obrolan, jalankan ulang, ekspor sitasi.

Ekspor sitasi tersedia dalam APA, IEEE, dan BibTeX; perbandingan paper
menghasilkan tabel dengan bukti halaman serta ekspor CSV/Markdown.

## Sumber paper

Pencarian menggabungkan hasil dari OpenAlex, Crossref, Semantic Scholar,
arXiv, PubMed, Europe PMC, dan DOAJ, lalu melakukan deduplikasi, filter, dan
rerank. Kegagalan satu sumber dilaporkan sebagai peringatan; pencarian gagal
hanya bila semua sumber gagal. Setiap klien memakai User-Agent berisi email
kontak (bila diisi), timeout, retry untuk 429/5xx, dan rate limit per sumber.
arXiv ditandai sebagai preprint. Gunakan hasil sesuai lisensi/ketentuan
attribution masing-masing sumber (metadata dan abstrak tetap milik penyedia
dan penerbit aslinya).

## Arsitektur

```mermaid
flowchart LR
  B[Browser: /, /chat, /koleksi, /riwayat] --> A[axum API + halaman statis]
  A --> J[(MySQL jobs)]
  J --> S[Search: OpenAlex/Crossref/S2/arXiv/PubMed/Europe PMC/DOAJ]
  S --> D[Dedupe, filter, rerank]
  D --> I[Ingestion: unduh PDF / abstrak]
  I --> C[Python pymupdf4llm: Markdown per halaman]
  C --> E[Embeddings bge-m3]
  E --> V[(MySQL: papers, chunks, vectors)]
  V --> R[Retrieval per halaman]
  R --> Q[LLM answer + validasi sitasi/halaman]
  Q --> B
  A --> X[Koleksi, riwayat, ekspor sitasi, perbandingan]
  X --> V
```

Alur singkat: job pencarian disimpan di MySQL; sumber paper dipanggil, hasil
diduplikasi dan difilter; paper populer bisa di-prefilter dengan embedding;
PDF diunduh/diunggah lalu dikonversi menjadi chunk per halaman dan di-embed;
pertanyaan mengambil chunk mirip, LLM menyusun jawaban, dan sitasi divalidasi
ke halaman chunk yang benar. Semua teks dari luar/model dirender dengan
`textContent`.

## Tes

```powershell
cd citeseek
cargo test
```

Tes tidak memakai jaringan/API sungguhan: LLM, embedding, sumber paper, unduhan,
dan konverter di-mock. Tes ber-DB berjalan ke MySQL `citeseek_test` dan
melewati dirinya sendiri bila `DATABASE_URL` tidak tersedia. `cargo clippy
--all-targets -- -D warnings` juga harus hijau.

## Batasan yang diketahui

- Paper berbayar umumnya hanya menyediakan abstrak; tanpa mengunggah PDF,
  isinya tidak bisa dikutip per halaman. Paper yang hanya abstrak ditandai
  jelas.
- Tidak ada OCR: PDF hasil scan tidak terbaca.
- Tabel, rumus, dan tata letak kompleks bisa terkonversi buruk oleh
  `pymupdf4llm`.
- Ketersediaan dan batas laju bergantung pada layanan pihak ketiga; tanpa
  `CONTACT_EMAIL` sebagian sumber membatasi laju lebih ketat.
- Hasil arXiv adalah preprint dan bisa berbeda dari versi terbit.

## Lisensi & Atribusi

CiteSeek © 2026 Afwan Gibran (gibrandevlab), dilisensikan di bawah
**GNU Affero General Public License v3.0 (AGPL-3.0)**. Teks lisensi lengkap
ada di [`LICENSE`](LICENSE), dan pemberitahuan hak cipta serta atribusi ada di
[`NOTICE`](NOTICE).

AGPL-3.0 mewajibkan siapa pun yang mendistribusikan atau menyediakan versi
modifikasi CiteSeek sebagai layanan jaringan untuk menawarkan kode sumber
yang sesuai kepada pengguna layanan tersebut.
