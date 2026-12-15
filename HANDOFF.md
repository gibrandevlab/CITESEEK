# HANDOFF — CiteSeek MVP

## Status milestone
- M1-M4 (skeleton, MySQL schema, OpenAlex/dedupe/filter, LLM/rerank) selesai.
- M5 (ingestion) dan M6 (search-and-answer, progress, validasi sitasi, halaman
  pencarian) SELESAI.
- Verifikasi: `cargo check`, `cargo clippy --all-targets -- -D warnings`, dan
  `cargo test` hijau. 51 tes lulus, 0 gagal, 0 dilewati.
- 5 tes berjalan ke MySQL `citeseek_test` (4 `db::tests::*`, 1 pipeline mocked);
  tidak ada tes DB yang dilewati.

## Struktur file (relevan)
```
citeseek/
  Cargo.toml, Cargo.lock, .env.example, .gitignore, requirements.txt
  src/main.rs      AppState { config, db, openalex, llm, embed, converter, http };
                   router `/`, `/api/health`, POST `/api/search`, GET `/api/jobs/{id}`
  src/config.rs, errors.rs, models.rs, prompts.rs, papers.rs, openalex.rs, llm.rs
  src/db.rs        DDL MySQL + init_db + tes DB
  src/store.rs     upsert paper, chunks+embeddings, load vektor, job CRUD
  src/embeddings.rs  klien `/embeddings`, batch 32, concurrency 3, rotasi key
  src/vector.rs    trait VectorStore + InMemoryVectorStore + cosine + encode/decode LE f32
  src/ingestion.rs PDF URL/upload stream/bytes, hash sha256, converter Python,
                   chunk 600 kata/overlap 75 per halaman, abstrak fallback, cache hash
  src/answer.rs    ringkasan chunk (relevance >=6), context [S#], ANSWER_PROMPT,
                   validasi sitasi + `[S1, hal. 5]`, source group per paper
  src/search.rs    pipeline search+answer + progress job MySQL + prefilter 40
  src/api.rs       POST /api/search (buat job lalu spawn), GET /api/jobs/{id}
  static/index.html      halaman search (form, progres polling, jawaban, sumber, paper)
  scripts/pdf_to_md.py   pymupdf4llm page_chunks -> JSON [{page,markdown}]
  sql/create_databases.sql
```

## Keputusan penting M5-M6
- Dependensi baru via `cargo add`: `sha2`, `futures`, `uuid` (v4), `tempfile`.
  `tempfile` dipakai tes; `requirements.txt` pin `pymupdf4llm==2.2`.
- PDF disimpan di `DATA_DIR/pdfs/<sha256>.pdf`; upload/download dibatasi 50 MB,
  cek `%PDF`, konverter timeout 300 detik, hasil kosong = error "pindai/OCR".
- Chunk per halaman tidak melintasi batas halaman; teks non-ASCII aman.
- Embedding disimpan `MEDIUMBLOB` little-endian f32, key `file_hash + model`;
  vektor untuk file hash yang sama disalin, tidak di-embed ulang.
- Abstrak-only memakai chunk tunggal `is_abstract=1`, `page=NULL`,
  `abstract_only=1`, `file_hash` = sha256 teks abstrak.
- Job search disimpan di MySQL; kegagalan satu paper/source = warning, bukan
  gagal total; job gagal menampilkan error jelas.
- Parsing sitasi: hanya `[S#]` yang ada di konteks yang dipertahankan; nomor
  halaman dan daftar sumber dibangun aplikasi dari metadata DB.
- `PdfConverter` punya mode mock `#[cfg(test)]` untuk tes pipeline tanpa Python.
- Konverter masih dipanggil per paper secara berurutan (limit 1 terpenuhi);
  download juga berurutan (di bawah limit 3).

## Masalah terbuka / langkah berikutnya
- M7: collections, save button, upload endpoint, chat page, quote panel PDF.js,
  penyajian PDF `/api/papers/{id}/pdf` (belum ada).
- `ingest_pdf_bytes`/`save_pdf_bytes` sudah ada dengan `#[allow(dead_code)]`
  dan disiapkan untuk endpoint upload M7.
- Prefilter embedding baru dipakai bila kandidat >40; halaman search belum
  menampilkan tombol simpan/upload atau navigasi `/chat`/`/koleksi`/`/riwayat`.
- Crossref dkk (M11), history/export (M9), comparison table (M10), README (belum).
- `created_at`/`updated_at` model masih `String` (job via DATE_FORMAT).
- Prompt tetap `.replace()`; `.env` gitignored dan tidak pernah dicetak.
- Linker MSVC tidak ada; toolchain GNU via `rustup override`; jalankan cargo
  dari dalam `citeseek/`.
