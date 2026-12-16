# NOTES_CITESEEK — Setup, Inspection, Plan

Tanggal: 2026-12-16
Branch: `feat/collections-rag` (dibuat dari `master`, working tree bersih)
Repo root (git): `C:\docker\www\citaseek` — crate Rust ada di subfolder `citeseek/`
(Catatan: `NOTES_CITESEEK.md` ini diletakkan di repo root git; crate root = `citeseek/`.)

## Setup / build

- Docker: **NOT FOUND: Dockerfile / docker-compose** di repo. Build/run memakai Cargo lokal.
- CI release (`.github/workflows/release.yml`): `cargo build --release --target ...` (matrix OS).
- Crate: `citeseek/Cargo.toml` (edition 2024, name `citeseek`, v1.1.1).
  - Dependencies yang ada: anyhow, axum 0.8 (multipart), dotenvy, open, futures, quick-xml,
    reqwest 0.13, lopdf 0.38, serde, serde_json, sha2, sqlx 0.9 (sqlite), thiserror, tokio,
    tracing, tracing-subscriber, uuid. Dev: tempfile, wiremock. Build: image, winres.
  - **Tidak ada** `tower-http`, `dirs`/`directories`, atau crate deteksi bahasa.
- Perintah (dijalankan dari `C:\docker\www\citaseek\citeseek`):
  - `cargo check`
  - `cargo test`
  - `cargo run`
- Baseline `cargo test` sudah dijalankan: **86 passed; 0 failed; 0 ignored**.
  (README.md menyebut test berjalan dengan mocks; bukan MySQL lagi — kode sekarang SQLite.)

## Repo findings

### File relevan

- `citeseek/src/main.rs` — `AppState`, `build_router`, semua route, startup; DB dibuka di
  `data_dir/citeseek.db` (`std::path::Path::new(&config.data_dir).join("citeseek.db")`).
- `citeseek/src/db.rs` — `init_db`, `init_db_with_options`, `test_pool`; migrasi
  `sqlx::migrate!("./migrations")`.
- `citeseek/migrations/0001_initial.sql` — satu-satunya migrasi.
- `citeseek/src/embeddings.rs` — **Multi-Key Embedding Pool** = `EmbeddingClient`.
- `citeseek/src/llm.rs` — `LlmClient` (`chat`, `expand_queries`, `rerank_papers`).
- `citeseek/src/search.rs` — pipeline pencarian (`run_search_inner`, `rank_by_embedding`,
  `search_source`, `SEARCH_SOURCES`).
- `citeseek/src/papers.rs` — `dedupe_papers`, `normalize_doi`, `normalized_title`,
  `apply_filters` (dedup DOI lalu normalized title sudah ada).
- `citeseek/src/ingestion.rs` — download/simpan PDF, `PdfConverter`, `chunk_pages`,
  `ingest_pdf_url`, `ingest_pdf_bytes`, `ingest_abstract`, `ensure_not_scanned`.
- `citeseek/src/collections.rs` — CRUD koleksi, `save_paper_to_collection`,
  `upload_pdf_to_collection`.
- `citeseek/src/chat.rs` — chat koleksi (`run_chat_inner`), retrieval chunk via
  `store::load_chunks_with_vectors` lalu LLM `answer::answer_question`.
- `citeseek/src/store.rs` — query papers/chunks/embeddings/jobs.
- `citeseek/src/ai.rs` — provider LLM/embedding di DB (`ai_providers`, `ai_api_keys`),
  `claim_credentials`, `active_credentials`, route `/api/ai/...`.
- `citeseek/src/vector.rs` — `cosine_similarity`, `encode_vector`/`decode_vector`,
  `InMemoryVectorStore`.
- `citeseek/src/prompts.rs` — prompt query-expansion, answer, follow-up, dll.
- `citeseek/src/answer.rs` — `SourceGroup { paper, citations }`, `SourceCitation`.
- `citeseek/src/e2e_tests.rs` — test end-to-end mocked.
- 7 adaptor sumber: `openalex.rs`, `crossref.rs`, `semantic_scholar.rs`, `arxiv.rs`,
  `pubmed.rs`, `europe_pmc.rs`, `doaj.rs`.
- `citeseek/scripts/pdf_to_md.py` (fallback Python; ekstraksi utama saat ini `lopdf` native).
- `citeseek/static/` — `index.html`, `chat.html`, `collections.html`, `riwayat.html`,
  `settings.html`, `tokens.css`, `assets/`, `pdfjs/`.

### Skema SQLite saat ini (dari `migrations/0001_initial.sql`)

- `papers(id TEXT PK, title, authors, journal, year, doi, abstract, pdf_url, url, source,
  cited_by_count, is_preprint, abstract_only, file_hash, created_at, updated_at)`
- `collections(id TEXT PK, name UNIQUE, created_at, updated_at)`
- `collection_papers(collection_id, paper_id, added_at, PK(collection_id,paper_id))`
- `chunks(id INTEGER PK AUTOINCREMENT, paper_id, page, chunk_index, text, is_abstract,
  created_at, UNIQUE(paper_id, chunk_index))`
- `embeddings(file_hash, model, chunk_id, vector BLOB, created_at,
  PK(file_hash, model, chunk_id))`
- `jobs(id, kind, status, message, error, result_json, created_at, updated_at)`
- `history(id, collection_id, kind, question, answer, sources_json, filters_json, llm_model,
  embed_model, paper_ids_json, created_at)`
- `ai_providers(id, role CHECK('llm','embedding'), provider_name, base_url, model_name,
  is_enabled, created_at)`
- `ai_api_keys(id, provider_id, key_label, api_key, is_active, last_used_at)`
- Trigger updated_at untuk papers/collections/jobs.

**Tidak ada** tabel `chunk_embeddings`, `documents`, tabel setting/workspace, kolom path PDF
relatif, kolom bahasa pada papers.

### Embedding pool: nama/path dan cara dipanggil

- Nama: `EmbeddingClient` di `citeseek/src/embeddings.rs`.
- Konstruksi: `EmbeddingClient::from_config(&config)?.with_db_pool(db.clone())` di
  `main.rs::AppState::from_config`; disimpan di `AppState.embed`.
- Metode: `embed(&[String]) -> Vec<Vec<f32>>` (batch 32, max concurrency 3, timeout 120s),
  `embed_one(&str)`, `model()`. Endpoint OpenAI-compatible POST `{base}/embeddings`.
- Pool key: `config.embed_api_keys()` (`OPENROUTER_API_KEYS` diprioritaskan, else
  `EMBED_API_KEY`) — fallback; bila DB punya provider role `embedding` aktif,
  `request_candidates` memakai `ai::claim_credentials(pool, "embedding")` dan memakai
  `candidate.model_name`/`candidate.base_url` dari DB.
- Dipakai di: `search.rs::rank_by_embedding`, `chat.rs::run_chat_inner`,
  `ingestion.rs::vectors_for_chunks` / ingest functions.
- Catatan model: `EmbeddingClient::model()` mengembalikan model dari `EMBED_MODEL`
  (default `bge-m3`), sedangkan request aktual bisa memakai `model_name` provider DB.
  Saat ini nama model yang direkam ke `embeddings.model` diambil dari `embed.model()`,
  jadi bisa tidak cocok dengan model provider DB. **NOT FOUND: validasi/konsistensi model
  antara DB provider dan `EmbeddingClient::model()`**.

### Model embedding sekarang

- Default `EMBED_MODEL=bge-m3` (`config.rs`, `.env.example`). Bisa dikonfigurasi lewat env
  dan lewat provider embedding di `/api/ai/providers` (tabel `ai_providers`).
- bge-m3 adalah model multilingual (EN/ID) — ini pengetahuan umum, **bukan** dicek oleh kode
  repo. Repo tidak punya penanda multibahasa/dimensi vektor. **NOT FOUND: konstanta dimensi
  vektor atau pengecekan multibahasa di repo**.
- Opsi model (belum ada di repo; dimensi harus diverifikasi ke dokumentasi provider):
  1. `bge-m3` (default sekarang) — multibahasa, dimensi 1024; gratis via Ollama; vektor
     tersimpan ±4 KB/vektor. Konsekuensi: cocok lintas bahasa, kualitas lokal bergantung Ollama.
  2. `multilingual-e5-large` — multibahasa, dimensi 1024; biasanya butuh prefix
     `query:`/`passage:`. Konsekuensi: perlu perubahan cara embed + semua vektor lama tidak
     bisa dibandingkan (model berbeda).
  3. `text-embedding-3-small` (OpenAI) — dimensi 1536, API berbayar. Konsekuensi: biaya/kuota,
     dimensi berubah, vektor lama tidak kompatibel; pilih hanya jika provider mendukung.
- Aturan: vektor beda model tidak boleh dibandingkan; tabel `embeddings` sudah menyimpan
  `model`.

### Bagaimana `static/` dilayani

- Halaman HTML di-embed ke binary dengan `include_str!` di `main.rs` (`/`, `/chat`,
  `/koleksi`, `/riwayat`, `/pengaturan-ai`); logo via `include_bytes!` di `/logo.png`.
- `static/assets/` lain dan `tokens.css` **tidak** punya route; `static/pdfjs/` juga tidak
  dilayani. **NOT FOUND: route `/static/...` / static file server**; tidak ada `tower-http`,
  tidak ada handling MIME `.mjs`.
- `chat.html` memuat PDF.js dari CDN `pdfjs-dist@3.11.174` (bukan `static/pdfjs`).
- `static/pdfjs/build/` dan `static/pdfjs/web/` sudah ada (commit `chore: add pdf.js dist`),
  belum dipakai kode.

### 7 sumber: bahasa dominan dan opsi bahasa API

Kode semua adaptor hanya mengirim string query; **tidak ada parameter bahasa/filter bahasa**
di adaptor mana pun. Fungsi `search(&self, query, ...)`:

| Sumber | Endpoint / parameter query | Opsi bahasa di kode |
|---|---|---|
| OpenAlex | GET `/works`: `search`, `filter` (konstanta OPENALEX_FILTER), `per-page`, `select` (+`api_key`) | tidak ada |
| Crossref | GET `/works`: `query`, `filter=type:journal-article`, `rows`, `select`, `mailto` | tidak ada |
| Semantic Scholar | GET `/graph/v1/paper/search`: `query`, `limit`, `fields` (+header `x-api-key`) | tidak ada |
| arXiv | GET `/api/query`: `search_query=all:{query}`, `start`, `max_results`, `sortBy=relevance` | tidak ada |
| PubMed | esearch `/entrez/eutils/esearch.fcgi`: `db=pubmed`, `term`, `retmode=json`, `retmax` lalu efetch XML | tidak ada |
| Europe PMC | GET `/europepmc/webservices/rest/search`: `query`, `format=json`, `pageSize`, `resultType=core` | tidak ada |
| DOAJ | GET `/api/search/articles/{query}` di path + `pageSize` | tidak ada |

- Bahasa dominan: tidak ada deklarasi di repo. Asumsi (berdasarkan sifat layanan, bukan
  kode): OpenAlex, Crossref, Semantic Scholar, arXiv, PubMed, Europe PMC didominasi metadata/
  abstrak Inggris; DOAJ mengindeks jurnal OA multibahasa (termasuk Indonesia) tetapi API
  tidak punya filter bahasa. **NOT FOUND: deklarasi bahasa sumber di repo.**

### Apakah ada klien LLM/chat untuk terjemahan?

- Klien LLM/chat **ada**: `LlmClient` (`src/llm.rs`) `chat(&[ChatMessage])`, dengan pool key
  (DB provider role `llm` atau env). Dipakai untuk `expand_queries`, `rerank_papers`,
  rewrite follow-up (`chat.rs::rewrite_followup`), jawaban (`answer.rs`), ringkasan chunk.
- Fungsi/prompt khusus terjemahan query **NOT FOUND**. Saat ini pencarian memakai
  `llm.expand_queries(&question, 4)` untuk memperluas query, selalu memanggil LLM (tidak ada
  fallback bila LLM gagal/timeout).

## Exists vs. missing per phase

### Phase 1 — Schema & Local Workspace

- Ada: tabel `collections` + `collection_papers`; PDF disimpan di `DATA_DIR/pdfs/<sha256>.pdf`
  (bukan folder koleksi); `papers.file_hash`; validasi nama koleksi non-kosong/max 255
  (`collections.rs::clean_name`), tetapi **bukan** sanitasi filesystem.
- Tidak ada: tabel `chunk_embeddings`; kolom path PDF relatif; workspace root + layout
  `collections/<nama>/<Year>_<FirstAuthor>_<ShortTitle>.pdf`; setting workspace di
  Settings UI/DB; sanitasi filename + anti path traversal; test sanitasi/relative path.
- **NOT FOUND: tabel/kolom documents** — yang ada `papers`; **NOT FOUND: tabel settings**.

### Phase 2 — Search bilingual & abstract re-rank

- Ada: 7 sumber dipanggil paralel? **Tidak** — `run_search_inner` loop berurutan per query
  dan per sumber; query expansion LLM; dedup DOI/title; filter tahun/preprint/pdf; rerank
  embedding Title+Abstract (`rank_by_embedding`) dengan query asli; simpan ke koleksi dari
  kartu hasil (modal di `index.html`); unduh PDF OA di `save_paper_to_collection`; fallback
  metadata+abstrak bila PDF gagal; upload PDF lokal tersedia di halaman koleksi (bukan di
  modal hasil pencarian).
- Tidak ada: deteksi bahasa query; variasi EN+ID; pemilihan query per sumber; fallback
  terjemahan + indikator UI; field `language` per hasil; filter bahasa All/EN/ID; skor
  similarity yang diekspos (rerank membuang skor, `Paper` tidak punya field skor); badge
  similarity % dan badge bahasa; test cosine/re-rank tambahan (cosine ada di `vector.rs`),
  dedup masih 2 test lama; test per-source query selection/fallback terjemahan.
- Model: default bge-m3 multilingual, tetapi nama model aktual bisa dari provider DB
  (lihat catatan di atas).

### Phase 3 — Ingestion PDF -> Markdown -> Chunk -> Embed

- Ada: validasi PDF (`%PDF`, max 50 MB), download streaming, simpan hash; ekstraksi per
  halaman (prioritas `lopdf` native, fallback `scripts/pdf_to_md.py`); tolak PDF scan kosong
  dengan pesan jelas; `chunk_pages` (word-based 600 kata, overlap 75, per halaman, tidak
  lintas halaman); embed batch via pool; simpan ke `chunks` + `embeddings` dengan
  `file_hash` dan `model`; trigger ingest saat download/upload ke koleksi; test chunker &
  scanned PDF.
- Tidak ada: format Markdown bersih dengan marker `<!-- page: N -->` (ekstraksi sekarang
  teks per halaman, bukan Markdown terstruktur); tabel `chunk_embeddings` (doc_id,
  collection_id, page_number, chunk_index, markdown_text, embedding BLOB, embedding_model);
  penyimpanan per folder koleksi; test "empty text" tambahan (scanned test ada, tapi tidak
  ada test ingestion yang memverifikasi status gagal pada alur koleksi? — test `ensure_not_scanned`
  ada).
- **NOT FOUND: penanda `<!-- page: N -->` di repo.**

### Phase 4 — Collection Chat pure semantic retrieval

- Ada: embed query chat (1 call `embed_one`) lalu retrieval cosine Top-12 chunk dari paper
  dalam koleksi (`load_chunks_with_vectors` + `InMemoryVectorStore`), scoping lewat
  `paper_ids` koleksi; jawaban LLM dengan sitasi halaman (`answer_question`); chat merespons
  `sources` (paper + citations: key, page, is_abstract, chunk_index, text, label); UI chat
  menampilkan kutipan dan merender halaman PDF via CDN.
- Tidak ada: retrieval murni chunk penuh saja — saat ini `chunks` termasuk `is_abstract=1`
  (abstract chunk ikut dicari); tabel `chunk_embeddings`; kartu ranking dengan skor
  (SourceCitation tidak punya score; ranking UI tidak ada), tombol "Open in PDF (Page X)";
  test top-K ordering & collection scoping (hanya ada test history); endpoint khusus ranking.
- **NOT FOUND: field skor di `SourceCitation`/`SourceGroup`.**

### Phase 5 — Embedded PDF.js viewer + page jump & highlight

- Ada: dist pdf.js di `citeseek/static/pdfjs/build/` dan `web/`; route PDF lama
  `/api/papers/{id}/pdf` (validasi hash 64 hex, file di `data/pdfs/<hash>.pdf`); UI chat
  merender satu halaman via PDF.js CDN.
- Tidak ada: penyajian file statis `/static/...` (termasuk `.mjs` MIME `text/javascript`);
  route `/api/collections/{collection_id}/documents/{doc_id}/pdf` dengan validasi workspace
  root; viewer URL `/static/pdfjs/web/viewer.html?file=...&page=...&highlight=...`; script
  jump + highlight `<mark class="citeseek-highlight">`; test validasi path traversal.
- Catatan: `citeseek/static/pdfjs/web/compressed.tracemonkey-pldi-09.pdf` ada di dist (jangan
  diubah).

### Phase 6 — Final verification

- Belum ada (dikerjakan setelah semua fase).

## NOT FOUND / assumptions

- NOT FOUND: Dockerfile / docker-compose; build memakai Cargo lokal.
- NOT FOUND: route/static file server untuk `static/`; MIME `.mjs`; `tower-http`.
- NOT FOUND: tabel `chunk_embeddings`, tabel `documents`, tabel/kolom setting workspace.
- NOT FOUND: kolom path PDF relatif, sanitasi nama koleksi/file untuk filesystem, pengecekan
  path traversal.
- NOT FOUND: fungsi/prompt terjemahan LLM; deteksi bahasa; field bahasa pada hasil; filter
  bahasa; skor similarity yang diekspos ke UI.
- NOT FOUND: parameter bahasa di 7 adaptor sumber; deklarasi bahasa dominan masing-masing.
- NOT FOUND: route `/api/collections/{collection_id}/documents/{doc_id}/pdf`, viewer lokal,
  script highlight.
- NOT FOUND: konstanta dimensi embedding di repo; validasi konsistensi model embedding DB
  vs env.
- NOT FOUND: tombol "Upload Local PDF" di modal simpan hasil pencarian (upload ada di
  halaman koleksi).
- Asumsi 1: "document" = baris `papers`; keanggotaan koleksi = `collection_papers`; tidak
  membuat tabel `documents` baru kecuali diperlukan.
- Asumsi 2: default bge-m3 dianggap multilingual; opsi model & dimensi harus diverifikasi
  ke dokumentasi provider sebelum dipakai.
- Asumsi 3: repo root = `C:\docker\www\citaseek` (git root); crate di `citeseek/`; semua
  perintah cargo dijalankan dari `citeseek/`.
- Asumsi 4: retrieval chat saat ini ikut mencari chunk abstrak; Phase 4 akan membatasi ke
  chunk penuh via `chunk_embeddings`.
- Asumsi 5: lokasi workspace default `Documents/CiteSeek/` diresolusi dari OS; rencana
  memakai env/`dirs` (belum ada crate). Ada masalah bootstrap: DB saat ini dibuka dari
  `DATA_DIR/citeseek.db` sebelum setting workspace bisa dibaca; perlu keputusan desain
  (setting disimpan di SQLite `app_settings` dan DB tetap di `DATA_DIR` sementara folder
  koleksi mengikuti workspace; atau pindahkan DB hanya setelah user mengganti setting dan
  restart). **Ini masih belum jelas.**
- Asumsi 6: source EN-dominan: OpenAlex, Crossref, Semantic Scholar, arXiv, PubMed, Europe
  PMC; DOAJ dianggap multibahasa (kirim kedua varian). Belum ada verifikasi kode.
- Asumsi 7: tidak ada OCR (README menyatakan PDF hasil scan tidak terbaca).

## Plan per phase (berdasarkan kode yang dibaca)

### Phase 1 — Schema & Local Workspace

File:
- Baru: `citeseek/migrations/0002_collections_workspace.sql` — `ALTER TABLE papers ADD COLUMN
  pdf_rel_path TEXT` (atau kolom serupa; simpan path relatif terhadap workspace), `CREATE
  TABLE chunk_embeddings (id INTEGER PK AUTOINCREMENT, doc_id TEXT NOT NULL, collection_id
  TEXT NOT NULL, page_number INTEGER, chunk_index INTEGER NOT NULL, markdown_text TEXT NOT
  NULL, embedding BLOB NOT NULL, embedding_model TEXT NOT NULL, created_at TEXT)` + indeks
  `(collection_id, embedding_model)`, `(doc_id)`; tabel setting bila dipilih
  (`app_settings(key TEXT PK, value TEXT)`).
- Baru: `citeseek/src/workspace.rs` — `Workspace` (root path), `default_workspace_root()`,
  `sanitize_name(raw: &str) -> String`, `document_filename(year, first_author, title)`,
  `resolve_relative(root, rel) -> Result<PathBuf, AppError>` yang menolak `..`, absolute
  path, dan hasil di luar root, `collection_dir(collection_name)`, `ensure_workspace()`.
- Ubah: `config.rs` (default workspace? setting di SQLite/`app_settings`; fungsi baca/tulis
  setting), `main.rs` (route `GET/PUT /api/settings/workspace` atau endpoint setting),
  `api.rs` (handler), `collections.rs` (simpan/ambil path relatif, sanitasi saat buat
  koleksi), `ingestion.rs` (simpan PDF ke workspace/collections/<koleksi>/... bukan
  `data/pdfs`; catat `file_hash` dan path relatif), `store.rs` (baca/tulis `pdf_rel_path`),
  `static/settings.html` (field workspace), `static/collections.html`/`index.html` (pesan
  path).
- Test: sanitasi nama koleksi/file (karakter ilegal, `..`, absolute, kosong), `resolve_relative`
  menolak traversal, round-trip path relatif. Jangan edit migrasi lama. Setelah selesai:
  `cargo check`, `cargo test`, commit `phase 1: <summary>`.

### Phase 2 — Search bilingual & 2A-2F

- 2A: dokumentasikan di notes (sudah di atas) model default bge-m3 multibahasa; buat nama
  model benar-benar tercatat (ambil dari provider yang benar; jangan bandingkan beda model).
  Tidak menukar model default secara diam-diam.
- 2B: modul baru `citeseek/src/query_lang.rs` (atau fungsi di `search.rs`) berisi
  `detect_language(text) -> Lang` heuristik tanpa dependency, `build_query_variants(question,
  lang)`; tambah prompt terjemahan di `prompts.rs` + fungsi di `llm.rs` (mis.
  `translate_query` / `translation_prompt`) dengan timeout & fallback ke query asli; tambah
  flag/indikator di `SearchResponse` (mis. `warnings` atau field baru) dan UI `index.html`.
  `search.rs`: pilih varian per sumber berdasarkan `SEARCH_SOURCES` (paralel dengan
  `futures::stream::iter(...).buffer_unordered`); bila terjemahan gagal -> pakai query asli
  + indikator.
- 2C: `papers::dedupe_papers` sudah dedup DOI + normalized title; tambah `language` dan
  `source` per hasil (field `language` di `Paper`/`SearchResult`; asumsi: tambah kolom
  `papers.language` di migrasi Phase 1 atau simpan di payload hasil saja — pilih minimal).
- 2D: ubah `search.rs::rank_by_embedding` agar mengembalikan skor cosine; embed query asli 1
  call, embed Title+Abstract batch dengan model yang sama, pakai `cosine_similarity`;
  tambahkan badge similarity % + badge bahasa di kartu `index.html`; filter All/EN/ID
  (permukaan `Filters`/query param + JS).
- 2E: modal simpan di `index.html` sudah ada; pindahkan download PDF ke
  `<workspace_root>/collections/<koleksi>/` lewat `workspace.rs`; bila tak ada PDF OA,
  simpan metadata+abstrak dan tampilkan tombol "Upload Local PDF" (hubungkan ke endpoint
  upload yang ada `POST /api/collections/{id}/upload` di `api.rs`).
- 2F test (mocked, tanpa jaringan): cosine & re-rank (perluas test `vector.rs`/`papers.rs`),
  dedup DOI/title (sudah ada), pemilihan query per sumber, fallback terjemahan; 86 test lama
  tetap hijau.

### Phase 3 — Ingestion PDF -> Markdown -> Chunk -> Embed

- `ingestion.rs`: tambah konversi Markdown per halaman dengan marker `<!-- page: N -->`
  (dari `PdfConverter::convert` / `PageChunk`); simpan PDF ke folder koleksi via
  `workspace.rs`; `chunk_pages` dipertahankan/diperluas untuk menghasilkan
  `markdown_text` + `page_number`; embed dengan model dari pool (catat `embedding_model`
  aktual); tulis ke `chunk_embeddings` lewat fungsi baru di `store.rs` (mis.
  `save_chunk_embeddings`), tetap mempertahankan tabel `chunks`/`embeddings` atau migrasi
  sesuai kebutuhan agar 86 test lama tidak rusak; status gagal jelas untuk PDF scan/kosong.
- Trigger: panggil dari `collections.rs::save_paper_to_collection` dan
  `upload_pdf_to_collection` setelah PDF tersimpan.
- Test: chunker (batas halaman, overlap, teks kosong), scanned/empty PDF gagal dengan status
  jelas.

### Phase 4 — Collection Chat semantic chunk retrieval

- `chat.rs`: embed input chat 1 call; cari di `chunk_embeddings` dengan filter
  `collection_id = active` dan `embedding_model` sama (bukan lewat paper_ids saja); Top-K
  cosine; kembalikan kartu ranking (skor, judul dokumen, page_number, snippet Markdown, aksi
  buka PDF halaman X) — perluas `ChatResponse`/`SourceGroup` atau tipe baru di `chat.rs`;
  pastikan chunk koleksi lain tidak pernah ikut (query SQL `WHERE collection_id = ?`).
- `store.rs`: fungsi `load_chunk_embeddings(pool, collection_id, model)`.
- `static/chat.html`: tampilkan kartu ranking + skor + tombol "Open in PDF (Page X)".
- Test: urutan top-K; scoping koleksi (chunk koleksi lain tidak muncul).

### Phase 5 — PDF.js viewer

- `main.rs`: sajikan `static/` (mis. route `/static/{*path}` handler manual dengan MIME map
  termasuk `.mjs -> text/javascript`, atau `tower-http` ServeDir — belum ada di
  Cargo.toml; verifikasi versi sebelum menambah; prefer handler manual tanpa dependency).
  Jangan ubah `static/pdfjs/**`.
- `api.rs`: route baru `GET /api/collections/{collection_id}/documents/{doc_id}/pdf`
  streaming PDF dari `resolve_relative(workspace_root, pdf_rel_path)`, tolak path di luar
  root (403/400); nama route di `main.rs::build_router`.
- `static/chat.html` (dan/atau halaman viewer): buka viewer URL
  `/static/pdfjs/web/viewer.html?file=<encoded_pdf_url>&page=<n>&highlight=<encoded_snippet>`;
  tambah script pendamping yang menunggu viewer siap, jump ke halaman, normalisasi whitespace/
  line break pada text layer, bungkus span cocok dengan
  `<mark class="citeseek-highlight">` (kuning), scroll smooth.
- Test: validasi path/traversal (unit test `resolve_relative`/handler), route menolak `..`
  dan absolute path.

### Phase 6 — Final verification

- Jalankan `cargo check` dan `cargo test`; salin ringkasan output nyata; daftar file
  ditambah/diubah, yang belum selesai, semua asumsi.

## Rules

### ANTI-HALLUCINATION RULES

1. NEVER invent file names, modules, functions, structs, SQLite tables/columns, crates, or endpoints. Reference only what you READ from the repo.
2. If something is not found, write "NOT FOUND: <what>", choose the safest minimal option, state the assumption, continue.
3. New crates: check `Cargo.toml` first, use only versions that really exist on crates.io, justify each addition. Prefer no new dependency.
4. Minimal diffs. Never edit old migrations; add new ones.
5. Never claim "tests pass" without running `cargo test` and reading the output.
6. After every phase: `cargo check` (and `cargo test` if logic changed), fix failures, then `git commit -m "phase N: <summary>"`.
7. Token economy: targeted reads, no re-reading, terse output.
8. If your context was compacted or summarized, immediately re-read NOTES_CITESEEK.md and `git log --oneline -10` before continuing; do not rely on remembered names from before the compaction.

### PROJECT CONTEXT

- Stack: Rust backend + SQLite, embedded static web frontend (`static/`), Multi-Key Embedding API Pool (already exists).
- 86 unit tests currently pass; all must stay green; add tests for new modules.
- Never send raw PDF binary to an embedding model: PDF -> clean Markdown (with `<!-- page: N -->`) -> chunk -> embed.
- Abstract embeddings (Search) and full-text chunk embeddings (Collection Chat) live in separate SQLite tables.
- Every stored vector records the embedding model that produced it; never compare vectors from different models.
- Clean idiomatic Rust; vanilla HTML/CSS/JS; no unnecessary dependencies.

## Phase descriptions

### PHASE 1 — Schema & Local Workspace
- New migration (never edit old ones): collections, relative PDF path per document, and a `chunk_embeddings` table (doc_id, collection_id, page_number, chunk_index, markdown_text, embedding BLOB, embedding_model).
- Workspace manager: default `Documents/CiteSeek/`, changeable from the Settings UI (API endpoint + UI field), stored in config/SQLite. Layout:
  ```
  <workspace_root>/
  ├── citeseek.db
  └── collections/<sanitized-collection-name>/<Year>_<FirstAuthor>_<ShortTitle>.pdf
  ```
- Store ONLY relative paths in the DB so moving the folder across drives/machines never breaks links.
- Sanitize collection/file names; block path traversal (`..`, absolute paths).
- Unit tests: sanitization, relative-path handling.

### PHASE 2 — Search: bilingual (EN + ID) retrieval & abstract-embedding re-rank
2A. Check first: which embedding model the pool uses now and whether it is multilingual; each source's language and API options; whether an LLM client exists for translation. If the model is NOT multilingual: do not swap silently; make the model name configurable, record 2-3 options (name, vector dimension, consequences) in the notes, keep the current model as default, continue.
2B. Bilingual query: detect query language; produce Indonesian and English variants (keep technical terms untranslated where natural); send the matching variant to each source (EN sources get EN, ID sources get ID, mixed get both), in parallel. If translation fails/times out, fall back to the original query and show a visible UI indicator.
2C. Merge & dedup: dedup by DOI, else by normalized title (lowercase, strip punctuation/extra spaces). Keep `language` and `source` per result.
2D. Cross-lingual re-rank: do NOT download or embed full PDFs during search (metadata + abstracts only). Embed the user's ORIGINAL query (1 call) and (Title + Abstract) of each result in batches via the Multi-Key Pool with the SAME model. If a result has both ID and EN abstracts, use the better language match or the max score. Cosine similarity -> re-rank -> similarity % badge and language badge (EN/ID) on each card. Add a language filter: All / EN / ID.
2E. Save to Collection: dropdown/modal on each card to pick or create a collection. If an Open-Access PDF URL exists, download into `<workspace_root>/collections/<collection>/`. If paywalled/unavailable, save metadata + abstract and show an "Upload Local PDF" button.
2F. Tests: cosine similarity and re-ranking; dedup (same DOI; same title with different case/punctuation); per-source query selection and translation-failure fallback (mocked, no network). Old 86 tests stay green.

### PHASE 3 — Ingestion: PDF -> Markdown -> Chunk -> Embed
- Triggered whenever a PDF is added to a collection (auto-download or manual upload).
- Save the .pdf in the collection folder. Extract text page by page into clean Markdown (headings, paragraphs, lists, explicit `<!-- page: N -->` markers).
- Split into overlapping semantic chunks keeping doc_id, collection_id, page_number, chunk_index, markdown_text.
- Embed `markdown_text` via the Multi-Key Pool (same model as Phase 2) and persist to `chunk_embeddings` with the model name.
- Tests: chunker (page boundaries, overlap, empty text) and a scanned/empty-PDF case that fails gracefully with a clear status.

### PHASE 4 — Collection Chat: pure semantic chunk retrieval
- Embed the chat input (1 call). Search `chunk_embeddings` strictly within the active collection (full-text chunks, NOT abstracts). Works across languages because the model is shared.
- Rank Top-K by cosine similarity (Rank #1, #2, #3...). Each ranked card shows: score, document title, page number, matched Markdown snippet, and an "Open in PDF (Page X)" button.
- Tests: top-K ordering; collection scoping (chunks from other collections never appear).

### PHASE 5 — Embedded PDF.js viewer with page jump & highlight
- pdf.js (official dist) is ALREADY placed manually at `static/pdfjs/build/` and `static/pdfjs/web/`. Do not download or modify those files. Viewer URL: `/static/pdfjs/web/viewer.html?file=<encoded_pdf_url>&page=<n>&highlight=<encoded_snippet>`.
- Make sure the Rust server serves `.mjs` files with a JavaScript MIME type (`text/javascript`), otherwise the viewer fails to load.
- Safe route `/api/collections/:collection_id/documents/:doc_id/pdf` streaming the local PDF. Resolve the path inside the workspace root; reject anything outside it.
- Add a script alongside the viewer: jump to the page, normalize whitespace/line breaks in the text layer, wrap matching spans in `<mark class="citeseek-highlight">` (yellow), scroll smoothly into view.
- Tests: route path validation (traversal attempts rejected).

### PHASE 6 — Final verification
- Run `cargo check` and `cargo test`; paste real summarized output.
- List all files added/changed, what is unfinished, and every assumption made.

# DECISIONS (override conflicting parts of NOTES_CITESEEK.md)
This app is BYOK: the user chooses LLM/embedding provider, key and model via `ai_providers` / `ai_api_keys`. The app never picks a model.
1. FIRST fix the model-name mismatch: the embedding model recorded with every vector MUST be the model actually used in the request (provider `model_name` from DB when used, else the env model), not `EmbeddingClient::model()` blindly. Expose the actual model used from the embed call.
2. Retrieval (search re-rank and chat) must only compare vectors with the same model AND the same dimension. On mismatch: skip those vectors and surface a clear warning ("documents were embedded with another model, re-embed needed"); never panic.
3. Do NOT assume the model is multilingual. Remove the "model options" idea. Instead, show a hint in Settings that EN+ID search needs a multilingual embedding model.
4. Translation: do NOT add a new LLM call. Extend `expand_queries` (one call) to also return EN and ID variants. If no LLM provider is configured or the call fails, fall back to the original query with a visible UI indicator.
5. Keep `citeseek.db` in `DATA_DIR`. `workspace_root` only controls where collection PDF folders live; store it in a new `app_settings` table (default under the OS Documents folder via env/known-folder lookup, no new crate unless justified).
6. Backward compatibility: existing installs keep PDFs at `data/pdfs/<hash>.pdf`. `pdf_rel_path = NULL` means "use the legacy path". Never auto-move or delete old files; all existing routes keep working.
7. Do NOT create a new `chunk_embeddings` table. Reuse `chunks` + `embeddings`. Phase 4 filters `is_abstract = 0`; Phase 2 abstract embeddings keep using `is_abstract = 1` rows. Add only the columns/migrations that are truly missing (e.g. page marker handling, `pdf_rel_path`, language).
8. Search currently runs sources sequentially; make source calls concurrent with a sensible cap.

## Session 2 result

Done:
- Decision #1 first: `EmbeddingOutput`/`embed_with_model`, `embed_one_with_model`, and
  `resolve_model` in `citeseek/src/embeddings.rs`; ingestion, chat, compare, and collections
  now record/use the model actually returned by the embedding request instead of
  `EmbeddingClient::model()` blindly. Commit: `fix: record actual embedding model used`.
- Phase 1: migration `0002_workspace_settings.sql` (`papers.pdf_rel_path`,
  `papers.language`, `app_settings`); new `citeseek/src/workspace.rs` (default
  `Documents/CiteSeek` via env/`USERPROFILE`/`HOME`, sanitization, filename
  `<Year>_<FirstAuthor>_<ShortTitle>.pdf`, relative-path resolver rejecting absolute paths and
  `..`); settings API `GET/PUT /api/settings/workspace`; Settings UI field; ingestion stores new
  PDFs under `<workspace_root>/collections/<sanitized-name>/` and records relative
  `pdf_rel_path`. Existing `data/pdfs/<hash>.pdf` files remain supported when
  `pdf_rel_path = NULL`; no old files are moved/deleted. `citeseek.db` stays in `DATA_DIR`.
  Unit tests for sanitization and relative-path handling added. Commit:
  `phase 1: schema and local workspace`.
- Phase 2: `expand_queries` is one LLM call returning `QueryExpansion` with `queries`, `en`,
  and `id` variants; `query_lang::detect_language` heuristic; per-source variant selection
  (English sources get EN, DOAJ gets both EN+ID) with fallback to the original query and a
  visible warning; source calls are concurrent via `buffer_unordered` capped at 4; per-result
  `language` heuristic and `similarity` score exposed; language filter All/EN/ID; UI badges for
  similarity % and language; "Upload Local PDF" control after saving metadata-only results;
  Settings hint that EN+ID search needs a multilingual embedding model; model+dimension guard
  in search re-rank and chat retrieval with the warning
  "documents were embedded with another model, re-embed needed"; no `chunk_embeddings` table
  created. Tests added for language detection, variant selection/fallback, re-rank cosine/
  similarity, and dimension-mismatch skipping. Commit:
  `phase 2: bilingual search and embedding rerank`.

Verification (real output):
- `cargo check`: `Finished dev profile [unoptimized + debuginfo] target(s)`.
- `cargo test`: `test result: ok. 96 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`.

Not done:
- Phase 3 (Markdown page markers/chunk_embeddings reuse work), Phase 4 (collection chat
  `is_abstract = 0` filtering and ranking cards), Phase 5 (embedded PDF.js viewer), and
  Phase 6 final verification are not started.
- "Model options" was intentionally not implemented per Decision #3.

Assumptions:
- Source language mapping follows notes Assumption 6: OpenAlex, Crossref, Semantic Scholar,
  arXiv, PubMed, Europe PMC are English-oriented; DOAJ receives both EN and ID variants.
- Result language and query language come from a lightweight stopword heuristic; no new
  dependency or source API language filter was added.
- If the LLM returns only legacy query arrays (no `en`/`id`), sources that need a missing
  language fall back to the original question and show a warning.
- `CITESEEK_WORKSPACE_ROOT` and test-only Config lookup override the default workspace;
  changing the workspace setting does not move existing PDFs (unsafe auto-move is avoided).

## Session 3 result

Done:
- Phase 3 (`citeseek/src/ingestion.rs`, commit `phase 3: markdown page markers for
  ingestion pipeline`): pipeline ekstraksi kini menghasilkan Markdown bersih dengan marker
  eksplisit `<!-- page: N -->` lewat `clean_page_markdown`/`markdown_document`, lalu dipecah
  kembali per halaman via `split_markdown_pages` dan `chunk_markdown` (chunk tidak lintas
  halaman, page_number/chunk_index dipertahankan). `ingest_stored_pdf` memakai pipeline
  Markdown tersebut. Model embedding tetap dari `embed_with_model` dan tercatat di
  `embeddings.model`. Sesuai Decision #7 tidak membuat tabel `chunk_embeddings`; tetap
  memakai `chunks` + `embeddings`. Test baru: marker halaman + round-trip + page pada chunk,
  Markdown kosong tanpa chunk, PDF kosong/pindai gagal dengan pesan jelas sebelum embedding.
- Phase 4 (`citeseek/src/chat.rs`, `citeseek/src/store.rs`, `citeseek/static/chat.html`,
  commit `phase 4: full-text chunk ranking in collection chat`): retrieval chat hanya memakai
  chunk penuh (`is_abstract = 0`) milik koleksi aktif via
  `store::load_fulltext_chunks_for_collection` (JOIN `collection_papers` + filter
  `e.model`) dan `count_fulltext_vectors_with_other_model`. Embed pertanyaan 1 panggilan
  (`embed_one_with_model`), tetap ada guard model/dimensi + warning. `ChatResponse` mendapat
  field `ranked: Vec<RankedChunk>` (rank, score, paper_id, title, page, chunk_index, snippet,
  is_abstract); UI menampilkan kartu ranking "Rank #N", skor %, halaman, snippet, dan tombol
  "Open in PDF (Page X)" yang memakai panel kutipan/PDF yang sudah ada. Test baru: urutan
  top-K/rank & skor, scoping koleksi (chunk koleksi lain dan abstrak tidak ikut), filter
  model.

Verification (real output):
- Phase 3: `cargo check` `Finished dev profile [unoptimized + debuginfo] target(s)`;
  `cargo test` `test result: ok. 99 passed; 0 failed; 0 ignored`.
- Phase 4: `cargo check` `Finished dev profile [unoptimized + debuginfo] target(s)`;
  `cargo test` `test result: ok. 101 passed; 0 failed; 0 ignored`.

Not done:
- Phase 5 (embedded PDF.js viewer, route PDF koleksi, script jump/highlight) dan Phase 6
  (final verification) belum dikerjakan.
- Tombol "Open in PDF" Phase 4 masih memakai panel kutipan/route PDF lama; belum diarahkan
  ke viewer PDF.js lokal Phase 5.

Assumptions:
- Sesuai Decision #7, `chunks` tidak punya kolom `collection_id` khusus; scoping koleksi
  dilakukan lewat join `collection_papers` ke paper koleksi aktif, dan `markdown_text` = kolom
  `chunks.text` hasil pipeline Markdown.
- Marker `<!-- page: N -->` dipakai pada dokumen Markdown antara tahap ekstraksi dan chunking;
  marker tidak disimpan di teks chunk agar tidak mengganggu embedding.
- Ranking kartu memakai seluruh Top-12 hit cosine dari chunk penuh koleksi aktif; jawaban LLM
  dan `sources` tetap berdasarkan chunk yang lolos validasi sitasi.

## Session 4 result

Done:
- Phase 5 (`citeseek/src/static_files.rs`, `citeseek/src/main.rs`,
  `citeseek/src/api.rs`, `citeseek/src/store.rs`, `citeseek/static/chat.html`,
  `citeseek/static/pdfjs/web/citeseek-viewer.js`, commit
  `phase 5: embed pdf.js viewer with page jump and highlight`): route `/static/{*path}`
  menyajikan file statis dari `static/` (root via `CITESEEK_STATIC_DIR`, else
  `CARGO_MANIFEST_DIR/static`), `.mjs`/`.js` sebagai `text/javascript; charset=utf-8`,
  path traversal/absolut ditolak lewat `workspace::resolve_relative`. `/static/pdfjs/web/viewer.html`
  dilayani dengan menyisipkan `<script src="citeseek-viewer.js">` saat response tanpa mengubah
  file dist. Route PDF baru `GET /api/collections/{collection_id}/documents/{doc_id}/pdf`
  memeriksa keanggotaan koleksi lalu memakai jalur PDF yang sama dengan route lama
  (`pdf_rel_path` workspace atau fallback legacy `data/pdfs/<hash>.pdf`). Script pendamping
  membaca `?page=&highlight=`, jump ke halaman, menormalkan whitespace/line break pada span
  text layer, membungkus span cocok dengan `<mark class="citeseek-highlight">` (kuning), dan
  scroll smooth. `chat.html` memakai iframe viewer lokal, bukan CDN/canvas.
- Phase 6: verifikasi akhir dijalankan.

Verification (real output):
- Phase 5/6 `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 0.50s`.
- Phase 5/6 `cargo test`: `test result: ok. 103 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.57s`.

Not done:
- Tidak ada test HTTP end-to-end untuk handler statis/viewer/route PDF koleksi (hanya unit test
  MIME + validasi path traversal); verifikasi browser manual tidak dijalankan.
- Tidak ada perubahan pada file dist pdf.js; file tersebut tetap utuh.

Assumptions:
- `viewer.html` resmi tidak boleh diubah, jadi script disisipkan saat response oleh handler
  khusus; script pendamping diletakkan di `static/pdfjs/web/`.
- `?page=` dibaca oleh script pendamping (viewer resmi membaca `#page=`), dan `?file=` didukung
  viewer resmi.
- Highlight mencocokkan teks yang dinormalisasi per span atau gabungan span berurutan; skor
  kecocokan/ambiguitas tidak dihitung.
- Path PDF koleksi mengikuti aturan workspace (Decision #5/#6) dan route lama tetap ada.

## Session 5 result

### Inspeksi nilai hardcoded (sebelum perubahan)

- `citeseek/src/embeddings.rs`: `EMBED_TIMEOUT = 120s`, `BATCH_SIZE = 32`,
  `MAX_CONCURRENCY = 3`; tidak ada prefix query/passage; HTTP client timeout 120s.
- `citeseek/src/llm.rs`: `MAX_LLM_CONCURRENCY = 3`, `LLM_TIMEOUT = 180s`,
  `MAX_ABSTRACT_CHARS = 1200`; `ChatRequest.temperature` selalu dikirim `0`, tidak ada
  `max_tokens`.
- `citeseek/src/chat.rs`: `MAX_RETRIEVED_CHUNKS = 12` (Top-K retrieval), `MAX_HISTORY_TURNS = 3`,
  `DEFAULT_ANSWER_LENGTH = "ringkas dan padat"`; belum ada context token budget.
- `citeseek/src/search.rs`: `MAX_RANKED_PAPERS = 25`, `MAX_CONCURRENT_SOURCE_CALLS = 4`;
  tiap sumber dipanggil dengan limit 10.
- `citeseek/src/answer.rs`: `SUMMARY_CONCURRENCY = 3`, `MIN_RELEVANCE = 6.0`.
- `citeseek/src/ai.rs`: `test_connection` timeout 20s dan `max_tokens: 8` (khusus tes koneksi).
- `citeseek/src/config.rs`: tidak ada parameter batch/concurrency/timeout/Top-K/temperature.
- `citeseek/src/ingestion.rs`: `MAX_CHUNK_WORDS = 600`, `CHUNK_OVERLAP_WORDS = 75`
  (tidak diubah pada sesi ini).

Done:
- Migrasi baru `citeseek/migrations/0003_provider_options.sql`:
  `ALTER TABLE ai_providers ADD COLUMN options_json TEXT` (NULL = semua default; migrasi lama
  tidak diubah).
- Modul baru `citeseek/src/provider_options.rs`: `RawOptions` (semua field `Option`,
  `#[serde(default)]`, `deny_unknown_fields`), `EmbeddingOptions`, `LlmOptions`,
  `validate` (menolak nol/negatif/di luar rentang/field role salah/field tak dikenal),
  `merge_embedding`/`merge_llm` (satu-satunya tempat merge override di atas default + clamp),
  parser JSON tersimpan (JSON rusak/NULL -> default). Default: `batch_size=32`,
  `concurrency=3`, `timeout_secs=120`, prefix kosong, `chat_top_k=12`,
  `context_token_budget=32000`, `timeout_secs=180`, `max_output_tokens`/`temperature` = None.
- `embeddings.rs`: batch size, concurrency, timeout per-request, `query_prefix`/`passage_prefix`
  dari opsi provider aktif; `embed_query_with_model` dan `embed_passages_with_model`;
  dimensi vektor hasil respons pertama dicatat ke `app_settings`
  (`embedding_dimension:<provider_id>`). Semaphore tetap dihapus karena konkurensi diatur
  opsi. `ingestion.rs`, `search.rs`, `chat.rs`, `compare.rs` memakai jalur query/passage yang
  sesuai.
- `llm.rs`: `temperature`/`max_tokens` hanya diserialisasi jika di-override
  (`skip_serializing_if`); timeout per-request dari opsi provider.
- `ai.rs`: `options` diterima di create/update (opsional, tidak mengubah request lama),
  dikembalikan di list/create/update response sebagai
  `options: { defaults, effective, overridden }`, plus `dimension` read-only untuk embedding;
  `ProviderCredential` membawa `provider_id` dan `options_json`; helper
  `effective_llm_options` untuk chat.
- `chat.rs`: Top-K chat dari `options.chat_top_k` (default 12); `context_token_budget`
  dipakai `trim_evidence_to_budget` (perkiraan 4 karakter = 1 token; potong chunk terakhir
  atau buang sisanya).
- UI `static/settings.html`: per kartu provider ada `<details>` collapsed
  "Pengaturan lanjutan" berisi field sesuai role, placeholder = nilai default, nilai terisi
  hanya untuk field yang di-override, tombol "Simpan pengaturan" dan "Reset ke default",
  help satu baris berbahasa Indonesia, serta tampilan dimensi vektor read-only untuk
  embedding. Help prefix menyebut prefix berbeda membuat vektor tidak kompatibel sehingga
  perlu embedding ulang.
- Test baru: default = nilai lama; NULL/JSON rusak -> default; parsing/merge/clamp;
  penolakan nilai invalid (nol, negatif, di luar rentang, field role salah, field asing);
  batching mengikuti `batch_size` (wiremock, 5 teks/batch 2 -> 3 request); prefix query/passage
  diterapkan; dimensi tercatat; `temperature`/`max_tokens` hanya dikirim saat di-override;
  Top-K/context budget (helper + pembacaan opsi dari DB provider).

Verification (real output):
- `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 4.54s`.
- `cargo test`: `test result: ok. 118 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;
  finished in 0.59s`.

Not done:
- `temperature` default berubah dari "selalu kirim 0" menjadi "tidak dikirim bila tidak
  di-override", sesuai aturan fitur #5. Ini menyimpang dari aturan #2 (perilaku identik);
  test lama `expand_queries_sends_prompt_and_parses_fenced_json` diperbarui untuk memastikan
  field temperature/max_tokens tidak ada. Provider tanpa override kini memakai default
  provider untuk temperature.
- Konkurensi LLM (`MAX_LLM_CONCURRENCY = 3`) tidak diekspos karena tidak ada di daftar opsi
  LLM yang diminta.
- `MAX_RANKED_PAPERS`, `MAX_CONCURRENT_SOURCE_CALLS`, limit 10 per sumber,
  `MAX_HISTORY_TURNS`, `SUMMARY_CONCURRENCY`, `MIN_RELEVANCE`, dan timeout/max_tokens
  `test_connection` (20s/8) tidak dijadikan opsi.
- Chunk size 600 kata/overlap 75 tidak diubah (sesuai aturan #8). Rekomendasi: bila perlu,
  jadikan setting global aplikasi (bukan per-provider) karena mengubahnya mengubah seluruh
  vektor dan butuh re-embed.
- Tidak ada test HTTP end-to-end untuk create/update/list API opsi dan tidak ada verifikasi
  browser manual untuk UI.

Assumptions:
- Provider dengan `options_json` NULL atau JSON rusak selalu memakai default (tidak pernah
  gagal total).
- `context_token_budget` default 32000 dipilih karena tidak ada nilai hardcoded lama; dengan
  Top-K default 12 chunk (masing-masing ~600 kata) default ini tidak memotong apa pun pada
  pemakaian normal sehingga perilaku praktis sama.
- Jika ada beberapa provider aktif untuk satu role, konfigurasi batch/concurrency diambil dari
  provider aktif pertama; prefix dan timeout diterapkan per kandidat provider saat request.
- Prefix tidak disimpan sebagai metadata vektor; peringatan pencampuran hanya di help text UI.
  Vektor dengan prefix berbeda tetap tercatat dengan nama model yang sama.
- Dimensi vektor disimpan di `app_settings` (bukan kolom baru) karena aturan #3 membatasi
  satu kolom baru `options_json`; nilai yang ditampilkan adalah dimensi respons embedding
  sukses pertama per provider.

## Session 6 result

Done (commit `a4340e4`, `fix: keep temperature 0 default, add send_temperature option`):
- `citeseek/src/provider_options.rs`: `DEFAULT_TEMPERATURE = 0.0`; `RawOptions`/`LlmOptions`
  mendapat `send_temperature` (default `true`); field ini khusus role LLM (ditolak untuk
  embedding), ikut di `overridden_llm`, dan `merge_llm` mengisinya.
- `citeseek/src/llm.rs`: request `temperature` default 0 dikirim lagi saat `send_temperature`
  true (override user menggantikan 0); false -> field `temperature` tidak diserialisasi.
  `max_tokens` tetap hanya dikirim bila `max_output_tokens` di-override.
- Test lama `expand_queries_sends_prompt_and_parses_fenced_json` dikembalikan mengharapkan
  `temperature == 0.0`; test baru: `chat_omits_temperature_when_send_temperature_is_false`,
  `send_temperature_false_is_an_override`, dan `embedding_dimension_keys_are_per_provider`.
- `citeseek/static/settings.html`: input temperature (placeholder `0`), checkbox
  "Kirim parameter temperature" default checked, help "Matikan jika model menolak parameter
  ini."; checkbox selalu dikirim sebagai boolean saat simpan sehingga tidak tertimpa field lain.
- Pemeriksaan `dimension`: sudah per provider sejak Session 5
  (`app_settings` key `embedding_dimension:<provider_id>`), jadi tidak ada tabrakan antar
  provider dan **tidak ada migrasi baru**.

Verification (real output):
- `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 2.48s`.
- `cargo test`: `test result: ok. 121 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;
  finished in 0.60s`.

Not done:
- Tidak ada verifikasi browser manual untuk checkbox temperature di UI.

Assumptions:
- Nilai `temperature` yang tidak diisi user = 0 (default), bukan "tidak dikirim"; provider
  yang menolak temperature harus mematikan `send_temperature`.
- Checkbox `send_temperature` disimpan eksplisit saat disimpan UI (true/false) karena
  PATCH `options` mengganti seluruh `options_json`.

## Session 7 result

### Inspeksi (sebelum perubahan)

- Konkurensi & penjadwalan: `citeseek/src/search.rs` `MAX_CONCURRENT_SOURCE_CALLS = 4`;
  `build_source_tasks` membuat satu task `(Source, query)` per (sumber, varian query) dari
  `SEARCH_SOURCES` (7 sumber), lalu `stream::iter(tasks).map(...).buffer_unordered(4)`.
  Sumber berjalan paralel satu sama lain; tidak ada batas per-sumber selain interval.
- Retry/backoff: `citeseek/src/source_http.rs` `MAX_RETRIES = 3` (loop attempt 0..=3 =>
  4 percobaan), `DEFAULT_RETRY_DELAY = 500ms`, delay `retry_delay * 2^attempt`, hanya untuk
  HTTP 429/5xx, tanpa jitter, tanpa `Retry-After`, tanpa batas total tunggu, error transport
  tidak di-retry. `openalex.rs` punya salinan logika retry sendiri (3 retry, 500ms, range sama).
- Jumlah request per sumber per search: semua varian `expansion.english` (dari
  `llm.expand_queries(&question, 4)`) dikirim ke tiap sumber Inggris; DOAJ menerima EN+ID.
  Dedup sebelumnya hanya exact string.
- Rate limiter per sumber sebelum sesi ini: `RateLimiter` di `source_http.rs` hanya mengatur
  interval antar-start (`Mutex<Instant>`), tidak membatasi in-flight; arXiv 3 detik
  (`arxiv.rs`), S2 1 detik (`semantic_scholar.rs`), OpenAlex 100ms, PubMed 334ms (100ms bila
  `NCBI_API_KEY`), Europe PMC 200ms, DOAJ 500ms, Crossref via `with_min_interval`.
- API key Semantic Scholar: `Config.semantic_scholar_api_key` dari env
  `SEMANTIC_SCHOLAR_API_KEY` (`src/config.rs`), client dibuat di `main.rs::AppState::from_config`,
  dikirim sebagai header `x-api-key` di `semantic_scholar.rs` bila tidak kosong. Tidak ada
  mekanisme Settings/DB untuk key ini; `.env.example` sudah punya entri kosong.
- User-Agent: `source_http.rs::USER_AGENT` sudah deskriptif
  `"CiteSeek/1.0 (+https://github.com/gibrandevlab/CITESEEK; gibrandevlab)"` dan dipakai semua
  klien sumber, LLM, embedding, serta `AppState.http` (timeout sumber 20s, `AppState.http`
  120s); versinya hardcoded 1.0 padahal `Cargo.toml` 1.1.1.

### Done

- `source_http.rs`: `USER_AGENT` memakai `env!("CARGO_PKG_VERSION")` + URL repo yang sudah ada;
  `RateLimiter::sequential(interval)` / `with_max_in_flight` (semaphore in-flight, permit
  ditahan sampai body respons selesai lewat `SourceResponse`); `send_with_retry` menghormati
  `Retry-After` detik pada 429, fallback exponential backoff + jitter, retry error transport,
  batas total tunggu `MAX_RETRY_WAIT = 10s` per panggilan (saat cap tercapai -> error sumber,
  sumber lain tetap jalan); error 429 mempertahankan teks `HTTP 429` untuk klasifikasi UI.
- `arxiv.rs`: limiter sequential 3s. `semantic_scholar.rs`: limiter sequential 1s tanpa key,
  500ms bila `SEMANTIC_SCHOLAR_API_KEY` diisi. Sumber lain tetap interval lama; OpenAlex
  sekarang memakai jalur retry bersama `source_http` (interval 100ms tetap).
- `.env.example`: komentar satu baris di atas `SEMANTIC_SCHOLAR_API_KEY` tentang pelonggaran
  jeda bila key diisi.
- `search.rs`: arXiv dan Semantic Scholar menerima maksimal 2 query (pertanyaan asli + satu
  varian terbaik); dedup query setelah normalisasi (trim, rapikan spasi, lowercase) untuk
  semua sumber; warning per-sumber diringkas satu baris
  (`"Semantic Scholar: dibatasi (429), N query dilewati"` / `"arXiv: gagal dihubungi, N query
  dilewati"`); detail per-query hanya ke `tracing::warn!`; kegagalan sebagian tetap tidak
  menggagalkan seluruh search.
- Test baru: `Retry-After` dihormati, cap waktu retry gagal cepat, limiter sequential
  (spacing + in-flight <=1), UA berisi versi + URL repo, arXiv/S2 <=2 varian + dedup
  ternormalisasi, error berulang satu sumber menjadi satu warning, dan test search mock yang
  ada kini memverifikasi satu warning PubMed serta sumber gagal tidak menggagalkan job.

Verification (real output):
- `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s)`.
- `cargo test`: `test result: ok. 127 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`.

Commit:
- `032d121 fix: per-source sequential rate limit, retry-after and UA`
- `8ec39c2 fix: cap arxiv/S2 query variants and collapse source warnings`
- `8d3125f fix: route OpenAlex retries through shared policy`

### Not done

- Tidak ada verifikasi jaringan nyata ke arXiv/Semantic Scholar (semua test wiremock); perilaku
  429 aktual hanya terverifikasi lewat mock.
- `Retry-After` dalam format HTTP-date tidak didukung (hanya angka detik); header diabaikan
  untuk format itu dan fallback ke backoff.
- Rate limiter tidak berlaku untuk request non-search (mis. lookup DOI Crossref, unduh PDF
  memakai `AppState.http`).

### Assumptions

- "Batas total tunggu per source" diterapkan sebagai `MAX_RETRY_WAIT = 10s` per panggilan
  request sumber (retry/backoff); karena arXiv/S2 maksimal 2 query dan sequential, total waktu
  satu sumber tetap terbatas.
- Semantic Scholar dengan API key memakai jeda 500ms (dari 1s) sebagai pelonggaran konservatif.
- Cap 2 varian untuk arXiv/S2 = pertanyaan asli pengguna ditambah varian pertama yang tersedia
  untuk bahasa sumber; fallback ke pertanyaan asli tidak berubah.
- Normalisasi dedup query = trim + gabung whitespace + lowercase; teks query yang dikirim tidak
  diubah.

## Session 8 result

### Inspeksi (sebelum perubahan)

- Tabel: `history` (migrasi `0001_initial.sql`) dengan kolom `id, collection_id, kind,
  question, answer, sources_json, filters_json, llm_model, embed_model, paper_ids_json,
  created_at`. Indeks saat ini hanya `idx_history_collection`.
- Route `/riwayat`: `main.rs::history_page` (include `static/riwayat.html`); data diambil
  `GET /api/history` -> `api::list_history` -> `history::list_history`, respons
  `{ "entries": [...] }`. Handler mengembalikan field lama (`id, collection_id, kind,
  kind_label, question, answer, sources, paper_ids, filters, llm_model, embed_model,
  created_at`).
- Search saat ini **bukan single JSON dan bukan progresif**: `POST /api/search`
  (`api::start_search`) membuat job `store::create_job(&db, "search")`, spawn
  `search::run_search_job`, mengembalikan `{ "job_id": ... }`; hasil akhir ditulis ke
  `jobs.result_json` lewat `store::finish_job` dan client polling `GET /api/jobs/{id}`
  (`api::get_job`). Chat sama: `POST /api/chat` (`api::start_chat`) -> job `"chat"` ->
  `chat::run_chat_job` -> polling `/api/jobs/{id}`.
- Tipe: `Paper` di `models.rs` (sudah punya `url`, `pdf_url`, `doi`, `abstract_text`
  diserialisasi `"abstract"`, `source`, `language`, `similarity`); `SearchResponse` di
  `search.rs` (`question, answer, papers, sources, warnings, reused`, `embed_model` di-skip);
  `ChatResponse` di `chat.rs` (`question, standalone_question, answer, sources, ranked,
  warnings, reused`, `embed_model` di-skip); `RankedChunk` (`rank, score, paper_id, title,
  page, chunk_index, snippet, is_abstract`).
- `store.rs`: fungsi job ada (`create_job`, `update_job`, `fail_job`, `finish_job`,
  `get_job`) dan query papers/chunks/embeddings/koleksi. **NOT FOUND: fungsi history di
  `store.rs`** — semua fungsi history ada di `history.rs` (`NewHistory`, `save_history`,
  `list_history`, `find_reusable`, `parse_sources`, `normalize_paper_ids`).
- Axum 0.8 tersedia; SSE tidak butuh crate baru. Dipilih SSE manual (`Body::from_stream` +
  `tokio::sync::mpsc` + `futures::stream::unfold`) alih-alih polling partial `jobs.result_json`
  agar event dikirim real-time tanpa menambah dependency/feature baru.

### Desain

- Reuse tabel `history` sebagai penyimpanan session (bukan tabel baru): satu baris = satu
  session search/chat. Migrasi baru `0004_sessions.sql` menambah `session_title TEXT`,
  `status TEXT NOT NULL DEFAULT 'done'`, `results_json TEXT`, dan indeks
  `idx_history_created`. Migrasi lama tidak diubah. Baris lama otomatis `status='done'`,
  `results_json=NULL`, tetap muncul di daftar session dengan judul turunan dari question.
- Session dibuat dengan status `running` di awal kerja (`sessions::create_session`); saat
  selesai diisi snapshot (`sessions::complete_session`) dengan status `done`/`partial`; jika
  gagal di tengah ditandai `failed` (`sessions::fail_session`) berisi `{"error": "..."}`.
- Snapshot search menyimpan hasil final terurut beserta `rank` dan `score` (tanpa menjalankan
  ulang pencarian); snapshot chat menyimpan `messages`, `sources`, `ranked`, dan `pdf_targets`
  (collection_id, doc_id/paper_id, page, snippet, score, rank).
- Sumber pencarian dikelompokkan per source: tiap source menjalankan seluruh varian query-nya
  berurutan, antar-source tetap paralel dengan batas `MAX_CONCURRENT_SOURCE_CALLS = 4`.
  Ini memungkinkan satu event `source_done`/`source_failed` per source dengan warning
  terkolaps seperti Session 7.
- Event progress: `started` -> `source_done`/`source_failed` per source -> `scoring` ->
  `final` (plus `error` bila pipeline gagal). Paper pada `source_done` unranked
  (`similarity: null`) dan sudah didedup terhadap paper yang pernah dikirim.
- Platform streaming: `POST /api/search/stream` membuat session + `tokio::sync::mpsc`, spawn
  worker, dan mengembalikan `text/event-stream`. Jika client putus, receiver di-drop; worker
  tetap menyelesaikan pipeline dan menyimpan snapshot session (tidak panik, tidak ada task
  menggantung di luar worker).

### Done

- Migrasi `citeseek/migrations/0004_sessions.sql`.
- Modul baru `citeseek/src/sessions.rs`: tipe `SessionSummary`, `SessionDetail`, snapshot
  `SearchSnapshot`/`SearchSnapshotResult`, `ChatSnapshot`/`ChatSnapshotMessage`/`PdfTarget`,
  fungsi `create_session`, `complete_session`, `fail_session`, `list_sessions`,
  `get_session`, `delete_session`, `rename_session`, `search_snapshot_json`,
  `chat_snapshot_json`, `title_from_question`, `display_title`.
- `models.rs`/`history.rs`: `HistoryEntry` mendapat `session_title`, `status`,
  `results_json`; `list_history`/`from_row` membaca kolom baru; `find_reusable` hanya memakai
  baris `status='done'`.
- `search.rs`: event `SearchEvent` (+ `SourceDescriptor`), pipeline `run_search_inner` /
  `run_search_pipeline`, `run_search_stream_job`, `run_search_job` lama tetap ada dan tetap
  mengembalikan `SearchResponse` di job; session dibuat dan disimpan untuk kedua jalur.
- `chat.rs`: `run_chat_job` membuat session di awal, menyimpan snapshot chat di akhir
  (termasuk jalur `reused`), menandai `failed` saat error.
- `api.rs`/`main.rs`: route baru `POST /api/search/stream`, `GET /api/sessions`,
  `GET/DELETE/PATCH /api/sessions/{id}`; `GET /api/history` tetap ada (field baru ditambahkan
  secara aditif); `POST /api/search` dan `POST /api/chat` beserta polling `/api/jobs/{id}`
  tidak berubah.
- Test baru: round-trip create/list/get/rename/delete session; snapshot search round-trip
  mempertahankan link, skor, rank, filter; snapshot chat menyimpan messages/ranked/pdf_targets;
  baris history lama tetap terdaftar dan bisa dibuka; membuka session tidak memanggil
  embedding/LLM (MockServer zero request); urutan event streaming
  `started -> source_done/source_failed* -> scoring -> final`, source gagal mengirim
  `source_failed` dan pencarian tetap selesai, urutan final menurun berdasarkan skor.

### API contract (untuk frontend)

Base sama seperti sekarang; semua JSON UTF-8.

1. **Progressive search (SSE over POST)**
   - `POST /api/search/stream`
   - Request body sama dengan `POST /api/search`: `{ "question": "...", "filters": {...},
     "answer_length": null, "rerun": false }`.
   - Response `Content-Type: text/event-stream; charset=utf-8`, tiap event:
     `event: <name>\ndata: <json>\n\n`. Field `"event"` juga ada di dalam JSON data.
   - Urutan sukses: `started` -> `source_done`/`source_failed` (per source) -> `scoring` ->
     `final`.
   - Bentuk data:
     - `started`: `{"event":"started","session_id":"...","question":"...",
       "sources":[{"id":"openalex","label":"OpenAlex"}, ...7 sumber...]}`
     - `source_done`: `{"event":"source_done","source":"openalex","label":"OpenAlex",
       "papers":[{"id":...,"title":...,"authors":[...],"year":...,"journal":...,
       "doi":...,"url":...,"pdf_url":...,"abstract":...,"source":"open_alex",
       "language":...,"similarity":null, ...}], "warning":null}`
     - `source_failed`: `{"event":"source_failed","source":"pubmed","label":"PubMed",
       "warning":"PubMed: gagal dihubungi, 1 query dilewati"}`
     - `scoring`: `{"event":"scoring","candidates":12}`
     - `final`: `{"event":"final","session_id":"...","response":{SearchResponse}}`
     - `error`: `{"event":"error","session_id":"...","message":"..."}` lalu stream berakhir;
       session berstatus `failed`.
   - Karena POST, `EventSource` bawaan browser tidak bisa dipakai; frontend perlu membaca
     response stream via `fetch` + `ReadableStream` (parse blok `event:`/`data:`).
   - `POST /api/search` lama tetap mengembalikan `{"job_id":"..."}` dan hasil akhir tetap
     tersedia via `GET /api/jobs/{id}` (bentuk `SearchResponse` tidak berubah); session juga
     tersimpan, tetapi `session_id` tidak ditambahkan ke respons lama.

2. **Session list**
   - `GET /api/sessions?kind=search|chat&collection_id=<id>&limit=100&offset=0`
   - `kind` opsional; `limit` 1..200 (default 100); `offset` >=0 (default 0).
   - Respons: `{"sessions":[{"id":"...","kind":"search","kind_label":"Pencarian",
     "title":"...","question":"...","status":"running|done|partial|failed",
     "collection_id":null|"...","created_at":"YYYY-MM-DDTHH:MM:SS",
     "result_count":N,"has_results":true|false}]}`; urut terbaru dulu (`created_at DESC,
     id DESC`).

3. **Session detail (reopen, tanpa memanggil API eksternal)**
   - `GET /api/sessions/{id}` -> `{"session":{...}}`; 404 bila tidak ada.
   - Field: `id, kind, kind_label, title, question, status, collection_id, created_at,
     answer, sources, paper_ids, filters, llm_model, embed_model, results, has_results`.
   - `results` = snapshot ter-parse (lihat di bawah) atau `null` untuk baris lama.
   - Snapshot search (`results`):
     `{"kind":"search","question":"...","filters":{...},"warnings":[...],
     "llm_model":"...","embed_model":"..."|null,"result_count":N,
     "results":[{"rank":1,"score":0.87,"id":...,"title":...,"authors":[...],
     "year":...,"journal":...,"doi":...,"url":...,"pdf_url":...,"abstract":...,
     "source":"open_alex","language":"en","similarity":0.87,...}]}`
     (field Paper di-flatten; `score` dan `similarity` berisi skor cosine yang sama).
   - Snapshot chat (`results`):
     `{"kind":"chat","collection_id":"...","question":"...","standalone_question":"...",
     "answer":"...","messages":[{"role":"user"|"assistant","content":"..."}],
     "sources":[SourceGroup],"ranked":[{"rank":1,"score":0.8,"paper_id":"...",
     "title":"...","page":3,"chunk_index":0,"snippet":"...","is_abstract":false}],
     "pdf_targets":[{"collection_id":"...","doc_id":"...","paper_id":"...","title":"...",
     "page":3,"snippet":"...","score":0.8,"rank":1}],"warnings":[...],"reused":false,
     "llm_model":"...","embed_model":"...","result_count":N}`.
     Untuk "Open in PDF (Page X)" gunakan `pdf_targets` (atau `ranked` + collection_id
     top-level).

4. **Delete session**
   - `DELETE /api/sessions/{id}` -> `{"deleted":true}`; 404 bila tidak ada.

5. **Rename session**
   - `PATCH /api/sessions/{id}` body `{"title":"Judul baru"}` -> `{"session":{...}}`;
     400 bila kosong atau >200 karakter; 404 bila tidak ada.

6. **History lama**
   - `GET /api/history` tetap ada dengan bentuk respons lama; field aditif `title`,
     `session_title`, `status`, `has_results` ditambahkan. `GET /api/chat`, `POST /api/chat`,
     `GET /api/jobs/{id}`, dan job polling tidak berubah.

### Verification (real output)

- `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 1.75s`.
- `cargo test`: `test result: ok. 134 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;
  finished in 1.11s`.

### Not done

- Frontend tidak diubah: `index.html`, `chat.html`, `riwayat.html` masih memakai endpoint
  lama/polling job; belum ada UI daftar session, reopen, atau konsumsi SSE.
- Tidak ada test HTTP end-to-end untuk handler SSE `POST /api/search/stream` dan handler
  session (`GET/DELETE/PATCH /api/sessions`); yang diuji adalah pipeline event lewat channel,
  fungsi persistence session, dan route lama tetap lolos test e2e.
- Tidak ada verifikasi browser manual.
- Tidak ada endpoint pencarian teks di daftar session (hanya filter `kind`/`collection_id`
  dan pagination).

### Assumptions

- Satu pertukaran chat = satu baris session/riwayat. Riwayat multi-turn yang dikirim client
  (`request.history`) disimpan sebagai `messages` di snapshot chat; tidak ada `session_id`
  induk baru.
- Session chat dibuat untuk setiap job chat, termasuk respons `reused`; sesi search dibuat
  untuk jalur `/api/search` lama maupun `/api/search/stream`.
- Status `partial` untuk search yang selesai tetapi ada sumber gagal (warning mengandung
  `query dilewati`); chat sukses berstatus `done`.
- Dedup progresif `source_done` memakai DOI ternormalisasi lalu judul ternormalisasi; snapshot
  final memakai `papers::dedupe_papers` dan batas `MAX_RANKED_PAPERS = 25` seperti perilaku
  lama.
- Snapshot search hanya berisi hasil final yang sudah difilter/diurutkan; `filters` tetap
  disimpan baik di kolom `filters_json` maupun di dalam snapshot.
- Serialisasi `Paper.source` memakai serde yang sudah ada (`OpenAlex` -> `"open_alex"`), bukan
  `Source::as_str()` (`"openalex"`), karena snapshot memakai `Paper` apa adanya.
- Tidak ada crate atau feature Axum baru; SSE diimplementasikan manual dengan `Body::from_stream`.

## Session 9 result

### Inspeksi (sebelum perubahan)

- `static/index.html` dan `static/chat.html` memakai salinan CSS `tokens.css` secara inline;
  halaman di-embed dengan `include_str!` (`main.rs`), sedangkan aset dilayani lewat route
  `/static/{*path}` (`static_files.rs`; root `CARGO_MANIFEST_DIR/static` atau
  `CITESEEK_STATIC_DIR`). `tokens.css` dan `static/assets/*` tidak di-embed.
- Pencarian lama: `POST /api/search` + polling `/api/jobs/{id}`, render kartu di
  `renderPapers`. Chat lama: `POST /api/chat` + polling; viewer PDF chat memakai
  `#quote-panel` + iframe sendiri.
- Kontrak API yang dipakai hanya Session 8: SSE `POST /api/search/stream`, `GET
  /api/sessions[?kind=&limit=]`, `GET/DELETE/PATCH /api/sessions/{id}`, dan bentuk snapshot
  `results` search/chat.

### Done

- Aset shared baru (vanilla, tanpa dependency): `static/assets/citeseek-shell.css` dan
  `static/assets/citeseek-shell.js`, dipakai kedua halaman lewat route `/static/assets/...`.
  Modul berisi sidebar sesi kiri (daftar sesi mixed terbaru dulu, ikon per kind, filter
  Semua/Cari/Chat, judul truncate, waktu relatif, menu "..." + Hapus, "Sesi baru", toggle
  collapse tersimpan di localStorage dalam try/catch, drawer + FAB di layar <1200px, active
  highlight), sidebar Sumber kanan (judul single-line + persen; klik scroll ke kartu
  `cs-card-*`, center, flash ~1.5s, active), dan viewer PDF tunggal.
- `chat.html` memakai ulang shell untuk memuat sesi chat (pesan, ranked, sources,
  `pdf_targets`) dan membuka PDF lewat viewer shared; `#quote-panel` lama dihapus.
- `index.html` kini mengonsumsi SSE `POST /api/search/stream` via `fetch` +
  `ReadableStream` + parser blok `event:`/`data:`: `started` -> kartu progresif tanpa skor
  ("menghitung...") + item sidebar dengan persen placeholder, `source_done`/`source_failed`
  -> tambah kartu/item + warning terkolaps + skeleton berkurang, `scoring` -> label
  "Menghitung kemiripan", `final` -> isi skor/persen, reorder kartu + sidebar dengan FLIP
  (menghormati `prefers-reduced-motion`), label "Menyusun peringkat", simpan `?s=<id>`.
  Error event, abort/cancel, `pagehide`, dan error fetch menutup loading tanpa spinner macet.
- Deep link `/?s=<id>` dan `/chat?s=<id>` membuka snapshot lewat `GET /api/sessions/{id}`
  tanpa menjalankan ulang search/chat; sesi jenis lain dialihkan ke halaman yang benar.
  Modal simpan ke koleksi tetap dipakai oleh kartu hasil maupun snapshot search.
- Viewer PDF: satu panel shared per halaman, iframe dipakai ulang (ganti `src`) selama panel
  terbuka, iframe dihapus saat ditutup (X, Esc, backdrop), z-index di atas sidebar/kartu.
  Wide: split panel kanan, sidebar Sumber otomatis ditutup dan dipulihkan setelahnya.
  Narrow: full-screen. Ganti sesi/koleksi/chat baru menutup viewer lebih dulu.
- `citeseek/src/static_files.rs`: `embedded_asset` meng-embed kedua aset shell dengan
  `include_str!` dan melayannya dari handler `/static/{*path}` agar tetap terjangkau pada
  binary release tanpa folder `static/`; test unit `shell_assets_are_embedded` ditambahkan.

### Verification (real output)

- `cargo check`: `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 1.55s`.
- `cargo test`: `test result: ok. 135 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;
  finished in 1.10s`.
- `node --check` untuk `citeseek-shell.js` serta script inline `index.html`/`chat.html`:
  semuanya lolos (hanya pemeriksaan sintaks, bukan eksekusi browser).

### Not done / gaps

- Tidak ada verifikasi browser manual; perilaku runtime hanya diverifikasi dengan membaca
  jalur kode + `node --check`. Tidak ada test JS otomatis (sesuai aturan, tanpa framework).
- **NOT FOUND:** `session_id` pada respons `POST /api/chat` atau hasil job chat. Untuk chat
  live, sidebar di-highlight dengan heuristik: setelah `shell.sessions.refresh()`, pilih sesi
  chat terbaru dengan `question` sama persis; jika tidak ketemu, tidak ada highlight.
- **NOT FOUND:** event progresif untuk chat. Loading sidebar chat memakai pesan
  `job.message` yang ada: `mencari kutipan` -> "Mengambil sumber...", `menyusun jawaban` ->
  "Menyusun peringkat".
- Sesi lama dengan `results_json = NULL`: search hanya menampilkan pemberitahuan snapshot
  tidak tersedia; chat memulihkan dari `question`/`answer`/`sources` top-level (tanpa kartu
  ranked).
- Kartu search belum punya aksi buka PDF, jadi viewer baru dipakai di chat; modul viewer
  tetap di-mount di kedua halaman.
- CSS `#quote-panel` lama di `chat.html` masih ada (tidak dipakai); markup `#quote-panel`
  sudah dihapus.
- Aset statis lain (mis. `pdfjs/`) tetap berbasis filesystem seperti sebelumnya; binary
  release tanpa folder `static/` masih tidak bisa memuat pdf.js. Hanya dua aset shell baru
  yang di-embed.
- `cargo fmt -- --check` masih melaporkan diff format lama di beberapa file (bukan dari
  perubahan sesi ini); tidak diformat ulang agar diff tetap minimal.

### Assumptions

- State collapse sidebar disimpan untuk layar wide; pada layar narrow drawer dimulai
  tertutup dan state buka drawer tidak dipersist (FAB disediakan untuk membuka).
- Kartu dan item sidebar memakai key stabil dari `paperKey` (`id` -> `doi` -> judul
  ternormalisasi) untuk search; untuk chat dari `paper_id + chunk_index + page`.
- Highlight item Sumber melakukan scroll ke elemen ber-id `cs-card-*` (search) atau
  `chat-*` (chat); ID tersebut dibuat oleh helper `CiteSeekShell.domId`.
- Viewer wide dianggap non-modal (tidak ada backdrop) dan memberi ruang kanan pada body;
  backdrop hanya tampil di layar <1200px.

### Manual checklist

1. Buka `/` lebar >=1200px: sidebar kiri "Sesi" dan kanan "Sumber" tampil; toggle
   collapse/expand; reload tetap mengingat state.
2. Jalankan pencarian: kartu bertambah progresif tanpa skor, sidebar kanan menampilkan
   spinner + skeleton + label "Mencari di 7 sumber (x/7 selesai)"; saat `scoring` label
   "Menghitung kemiripan"; saat `final` skor terisi, urutan kartu/item berubah halus, label
   "Menyusun peringkat"; tidak ada reorder sebelum `final`.
3. Klik item di sidebar Sumber: halaman smooth-scroll ke kartu yang cocok, kartu di tengah,
   flash ~1.5s, item aktif.
4. Coba filter Semua/Cari/Chat, menu "..." -> Hapus, dan tombol "Sesi baru".
5. Reload `/?s=<id>`: snapshot search tampil tanpa request search baru; "Simpan ke Koleksi"
   masih membuka modal dan menyimpan. Buka sesi chat dari halaman search: pindah ke
   `/chat?s=<id>`.
6. Chat: kirim pesan, sidebar Sumber menampilkan loading (retrieving -> ranking) lalu
   ranked sources; tombol "Open in PDF (Page X)" membuka panel kanan, membuka item lain
   tidak menumpuk iframe, X/Esc/klik backdrop menutup dan iframe hilang; sidebar Sumber
   yang tadinya terbuka kembali setelah viewer ditutup.
7. Chat: klik sesi chat di sidebar kiri; pesan, ranked cards, dan tombol PDF bekerja; ganti
   koleksi menutup viewer dan mereset percakapan.
8. Layar <1200px: sidebar menjadi drawer, FAB kiri/kanan membuka drawer, Esc menutup
   drawer/viewer, viewer full-screen.
9. Ganti tema terang/gelap: warna sidebar, skeleton, viewer, dan badge mengikuti token.
10. Buka DevTools console: pastikan tidak ada error selama langkah 1-9.
