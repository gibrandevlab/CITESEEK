# HANDOFF — CiteSeek MVP

## Status milestone
- M1-M10 selesai. **M10 (tabel perbandingan 2-8 paper + ekspor CSV/Markdown)
  SELESAI.**
- Verifikasi akhir M10: `cargo check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` hijau. **71 tes lulus, 0 gagal, 0 dilewati.**
- 9 tes DB berjalan ke MySQL `citeseek_test` (termasuk `compare::tests`).
- Commit terakhir M10: `f3e9e7e`.

## Struktur file (relevan M9-M10)
```
citeseek/
  src/history.rs     simpan/daftar riwayat, ReuseKey + matches, parse_sources
  src/export.rs      ekspor sitasi APA/IEEE/BibTeX dari metadata, tanpa LLM
  src/compare.rs     perbandingan 2-8 paper: retrieval 5 chunk/paper via
                     embedding, ekstraksi JSON metode/data/hasil/keterbatasan
                     dengan validasi nomor halaman, render CSV/Markdown
  src/search.rs      SearchRequest.rerun, reuse jawaban search, simpan riwayat
  src/chat.rs        ChatRequest.rerun, reuse jawaban chat (tanpa history),
                     simpan riwayat chat per koleksi
  src/api.rs         GET /api/history, GET /api/export/citations, start_compare
  src/main.rs        route `/riwayat`, `/api/collections/{id}/compare`
  src/prompts.rs     + COMPARISON_SYSTEM / COMPARISON_PROMPT
  static/riwayat.html  filter koleksi, daftar entri, tombol jalankan ulang
  static/collections.html  unggah PDF, centang 2-8 paper, Bandingkan,
                     tabel hasil + unduh CSV/Markdown
  static/*.html      nav Riwayat + link ekspor sitasi
```

## Keputusan penting M9-M10
- Riwayat search disimpan dengan `collection_id = NULL, kind = 'search'`;
  riwayat chat dengan `collection_id` koleksi, `kind = 'chat'`.
- Reuse hanya jika question, filters_json, llm_model, embed_model, dan set
  paper_ids (dinormalisasi sort+dedup) sama. `rerun: true` melewati reuse.
- Chat hanya memakai reuse jika `history` kosong (follow-up tidak di-cache).
- `SearchResponse`/`ChatResponse` punya field `reused`; entri baru disimpan
  hanya jika `reused == false`.
- Ekspor sitasi endpoint: `/api/export/citations?format=apa|ieee|bibtex`
  dengan `paper_id` atau `collection_id`. Field kosong dihilangkan.
- Perbandingan memakai job MySQL (`kind = 'compare'`), field tanpa bukti
  ditulis persis `tidak disebutkan`, halaman model difilter ke halaman chunk
  yang benar-benar diambil. Satu paper gagal = warning + baris `tidak
  disebutkan`; semua gagal = job gagal.
- Semua teks eksternal/model dirender dengan `textContent`.

## Masalah terbuka / langkah berikutnya
- M11: Crossref, Semantic Scholar, arXiv, PubMed, Europe PMC, DOAJ sebagai
  sumber search (saat ini OpenAlex saja; Crossref baru lookup DOI).
- README.md belum ada.
- Linker MSVC tidak ada; toolchain GNU via `rustup override`; jalankan cargo
  dari dalam `citeseek/`.
