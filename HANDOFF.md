# HANDOFF — CiteSeek MVP

## Status milestone
- Milestone 1 (skeleton), 2 (models/prompts/schema MySQL) selesai; M3 (OpenAlex,
  dedupe, filter, wiremock) dan M4 (klien LLM, query expansion, rerank) SELESAI.
- Verifikasi akhir: `cargo check`, `cargo clippy --all-targets -- -D warnings`,
  dan `cargo test` hijau. 36 tes lulus, 0 gagal, 0 dilewati.
- 3 tes DB (`db::tests::*`) berjalan ke MySQL `citeseek_test` (bukan skip);
  migrasi MySQL sebelumnya ikut di-commit bersama M3-M4.

## Struktur file (relevan)
```
citeseek/
  Cargo.toml, Cargo.lock, .env.example, .gitignore
  src/main.rs      AppState { config, db }, GET /, /api/health
  src/config.rs    Config env; OPENALEX_BASE_URL; pool OPENROUTER_API_KEYS
  src/errors.rs    AppError + External/InvalidResponse (502)
  src/db.rs        DDL MySQL + init_db(url) + tes DB
  src/models.rs    Source, Paper (pdf_available()), Filters, Collection, Chunk, Job, HistoryEntry
  src/prompts.rs   prompt scaffold/prompts.py + helper .replace()
  src/papers.rs    normalize_doi, normalized_title, dedupe_papers, apply_filters/passes_filters
  src/openalex.rs  OpenAlexClient: timeout, UA+CONTACT_EMAIL, rate limiter, retry 429/5xx,
                   rebuild_abstract, normalisasi Paper
  src/llm.rs       LlmClient /chat/completions (temperature 0, semaphore 3, rotasi key),
                   parse JSON defensif + repair sekali, expand_queries, rerank_papers
  sql/create_databases.sql   SQL buat `citeseek` dan `citeseek_test` (user jalankan)
  static/index.html placeholder UI
```

## Keputusan penting
- Semua kode aplikasi di `citeseek/`; `.env` di-gitignore dan tidak pernah dicetak.
- MySQL 8.0 container `dev_mysql` (127.0.0.1:3306); hanya DB `citeseek` dan
  `citeseek_test`. App tidak membuat database.
- SQLx fitur `runtime-tokio`, `mysql`, `mysql-rsa`; runtime query (bukan macro
  `query!`). Upsert `INSERT ... AS new ON DUPLICATE KEY UPDATE ...`.
- Dependensi baru via `cargo add`: `reqwest` 0.13.5 (json/query/stream), `wiremock` (dev).
- OpenAlex: filter `type:article|preprint`, per-page 10, select field sesuai SPEC,
  API key lewat query bila ada. Abstrak dari `abstract_inverted_index`, DOI
  dinormalisasi lowercase tanpa prefix resolver, `is_preprint` dari `type`.
- Retry OpenAlex: maksimal 3 retry (total 4 percobaan) untuk 429/5xx dengan
  backoff eksponensial; 4xx lain tidak di-retry. Rate limiter per klien.
- Dedupe: DOI lowercase dulu, lalu judul ternormalisasi; field kosong diisi dari
  duplikat. Filter tahun membuang paper tanpa tahun.
- LLM: `temperature: 0`; JSON LLM dibersihkan dari code fence, retry sekali
  dengan instruksi perbaikan, error terlihat user bila tetap invalid.
- `.env` lokal (gitignored) memakai OpenRouter: base URL https://openrouter.ai/api/v1,
  LLM `openrouter/google/gemma-4-26b-a4b-it:free`, EMBED `openrouter/nvidia/nemotron-3.5-embed-1b:free`;
  5 key di `OPENROUTER_API_KEYS` (rotasi per request, fallback key terpisah).
- Prompt tetap memakai `.replace()`; brace JSON literal dipertahankan.
- Linker MSVC tidak ada; toolchain GNU via `rustup override` di folder
  `citeseek`. Jalankan cargo dari dalam `citeseek/`.

## Masalah terbuka / langkah berikutnya
- M5: ingestion (download/upload PDF, konverter Python, chunking per halaman,
  embedding, VectorStore); `DATA_DIR` belum dibuat otomatis.
- Route API fitur belum ada; M3-M4 masih berupa modul + unit test wiremock.
- Crossref dkk belum diimplementasikan (M11).
- `created_at`/`updated_at` model masih `String` meski kolom DATETIME.
- Belum ada README, migrasi versi schema, atau `scripts/`.
