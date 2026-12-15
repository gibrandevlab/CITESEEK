# HANDOFF — CiteSeek MVP

## Status milestone
- M1-M9 selesai. **M9 (riwayat per koleksi, `/riwayat`, jalankan ulang,
  ekspor sitasi APA/IEEE/BibTeX) SELESAI.**
- Verifikasi akhir M9: `cargo check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` hijau. **66 tes lulus, 0 gagal, 0 dilewati.**
- 8 tes DB berjalan ke MySQL `citeseek_test` (termasuk `history::tests`).
- Commit terakhir M9: `5d982b3`.

## Struktur file (relevan M9)
```
citeseek/
  src/history.rs     simpan/daftar riwayat, ReuseKey + matches, parse_sources
  src/export.rs      ekspor sitasi APA/IEEE/BibTeX dari metadata, tanpa LLM
  src/search.rs      SearchRequest.rerun, reuse jawaban search, simpan riwayat
  src/chat.rs        ChatRequest.rerun, reuse jawaban chat (tanpa history),
                     simpan riwayat chat per koleksi
  src/api.rs         GET /api/history, GET /api/export/citations
  src/main.rs        route `/riwayat`
  static/riwayat.html  filter koleksi, daftar entri, tombol jalankan ulang
  static/*.html      nav Riwayat + link ekspor sitasi
```

## Keputusan penting M9
- Riwayat search disimpan dengan `collection_id = NULL, kind = 'search'`;
  riwayat chat dengan `collection_id` koleksi, `kind = 'chat'`.
- Reuse hanya jika question, filters_json, llm_model, embed_model, dan set
  paper_ids (dinormalisasi sort+dedup) sama. `rerun: true` melewati reuse.
- Chat hanya memakai reuse jika `history` kosong (follow-up tidak di-cache).
- `SearchResponse`/`ChatResponse` punya field `reused`; entri baru disimpan
  hanya jika `reused == false`.
- Ekspor sitasi endpoint: `/api/export/citations?format=apa|ieee|bibtex`
  dengan `paper_id` atau `collection_id`. Field kosong dihilangkan.
- Semua teks eksternal/model tetap dirender dengan `textContent`.

## Masalah terbuka / langkah berikutnya
- M10: tabel perbandingan 2-8 paper (metode/data/hasil/keterbatasan) dari
  chunk + nomor halaman, ekspor CSV/Markdown.
- M11: Crossref, Semantic Scholar, arXiv, PubMed, Europe PMC, DOAJ sebagai
  sumber search (saat ini OpenAlex saja; Crossref baru lookup DOI).
- README.md belum ada.
- Linker MSVC tidak ada; toolchain GNU via `rustup override`; jalankan cargo
  dari dalam `citeseek/`.
