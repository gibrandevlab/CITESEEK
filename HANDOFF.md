# HANDOFF — CiteSeek MVP

## Status milestone
- M1-M11 selesai. **M11 (sumber paper ganda) SELESAI.**
- Verifikasi akhir: `cargo check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` hijau. **87 tes lulus, 0 gagal, 0 dilewati.**
- Tes DB berjalan ke MySQL `citeseek_test`; tidak ada panggilan jaringan nyata
  (semua base URL sumber di-override ke wiremock).
- Commit: `ffadd0c` (M1-M8), `5d982b3` (M9), `f3e9e7e` (M10),
  `700b272` (M11). README + update HANDOFF ini menyusul dalam commit terpisah.

## Struktur file (relevan M11 + README)
```
README.md            setup Python/Ollama, env, cargo run, arsitektur, batasan
citeseek/
  src/search.rs      SEARCH_SOURCES: OpenAlex, Crossref, Semantic Scholar,
                     arXiv, PubMed, Europe PMC, DOAJ; loop sumber+query, gagal
                     satu sumber jadi warning, reuse & riwayat (M9)
  src/source_http.rs RateLimiter, user_agent, send_with_retry (timeout 20s,
                     retry 3x backoff untuk 429/5xx)
  src/xml.rs         parser XML kecil berbasis quick-xml 0.42 (namespace,
                     entity, mixed content)
  src/crossref.rs    search + lookup DOI, normalize_work(requested_doi)
  src/semantic_scholar.rs  /graph/v1/paper/search, x-api-key opsional
  src/arxiv.rs       Atom /api/query, is_preprint=true, pdf dari link
  src/pubmed.rs      esearch JSON + efetch XML, limiter 334ms/100ms
  src/europe_pmc.rs  resultType=core, pdf dari fullTextUrlList
  src/doaj.rs        /api/search/articles/{query}, parse bibjson
  src/config.rs      + base URL override semua sumber
  .env.example       + 5 base URL baru
  Cargo.toml         + quick-xml 0.42.0
```
- M9: `history.rs`, `export.rs`, `static/riwayat.html`.
- M10: `compare.rs`, `static/collections.html` (checkbox + unduh CSV/Markdown).

## Keputusan penting
- Sumber paper memakai enum `Source` + match (bukan trait object async); tiap
  klien punya rate limiter, timeout, retry, dan `*_BASE_URL` untuk tes.
- Kegagalan satu sumber/query dicatat sebagai warning; error hanya jika semua
  percobaan gagal dan tidak ada paper.
- `quick-xml` ditambahkan untuk parsing XML Atom/PubMed (sesuai stack SPEC).
- Tes search memakai base URL Crossref `/crossref` terpisah dari OpenAlex
  `/works`, dan memverifikasi warning sumber gagal tidak menggagalkan search.
- Riwayat search `collection_id=NULL, kind='search'`; chat per koleksi,
  `kind='chat'`. Reuse search cocok question+filters+model+set paper_ids;
  chat hanya di-reuse jika history kosong. `rerun: true` melewati reuse.
- Ekspor sitasi: `/api/export/citations?format=apa|ieee|bibtex` dengan
  `paper_id` atau `collection_id`. Perbandingan: job `kind='compare'`,
  halaman model divalidasi ke halaman chunk, field tanpa bukti `tidak disebutkan`.
- Semua teks eksternal/model dirender dengan `textContent`.
- Tidak ada `unwrap()/expect()` di luar tes/startup; SQL dinamis memakai
  `sqlx::AssertSqlSafe` (sqlx 0.9).

## Masalah terbuka / catatan
- `tempfile` masih di `[dependencies]` (hanya dipakai tes) sehingga manifest
  warning; tidak di-deny. `python3` default di Windows perlu `PYTHON_BIN`.
- Flaky sekali saat run paralel pertama (compare/search DB) lalu stabil pada
  3 run berikutnya; belum ada bukti deterministik untuk diperbaiki.
- Linker MSVC tidak tersedia di mesin ini; toolchain GNU via `rustup override`,
  jalankan cargo dari dalam `citeseek/`.
