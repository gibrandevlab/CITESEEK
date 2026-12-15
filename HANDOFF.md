# HANDOFF — CiteSeek MVP

## Status milestone
- M1-M6 selesai. **M7 (koleksi, simpan/unggah PDF, chat, panel kutipan PDF.js)
  dan M8 (tes end-to-end bermock) SELESAI.**
- Verifikasi akhir: `cargo check`, `cargo clippy --all-targets -- -D warnings`,
  dan `cargo test -- --nocapture` hijau. **57 tes lulus, 0 gagal, 0 dilewati.**
- 7 tes DB berjalan ke MySQL `citeseek_test`: 4 `db::tests::*`, 1 pipeline
  search, 1 koleksi, 1 end-to-end. Tidak ada tes DB yang dilewati.

## Struktur file (relevan M7-M8)
```
citeseek/
  src/main.rs        AppState; route `/`, `/chat`, `/koleksi`; API lengkap;
                     DefaultBodyLimit 60 MB
  src/api.rs         search/job, collections CRUD, simpan paper,
                     upload multipart, chat job, PDF `/api/papers/{id}/pdf`
  src/collections.rs CRUD koleksi + membership, simpan paper (reuse cache),
                     upload PDF + metadata (Crossref opsional)
  src/chat.rs        chat per koleksi, rewrite follow-up (3 turn), retrieval
                     hanya paper koleksi, job progress
  src/crossref.rs    lookup DOI untuk upload (base URL dapat di-override)
  src/prompts.rs     + FOLLOWUP_REWRITE_PROMPT / fill_followup_prompt
  static/index.html  tombol Simpan PDF/Upload PDF, pilih/buat koleksi,
                     panel kutipan + PDF.js 3.11.174 dari jsDelivr
  static/chat.html   halaman chat per koleksi + panel kutipan
  static/collections.html  buat/ubah/hapus koleksi, lihat/keluarkan paper,
                     unggah PDF dengan DOI/metadata manual
  src/e2e_tests.rs   search -> simpan -> upload -> chat (isolasi koleksi) ->
                     follow-up -> sajikan PDF, semua mock wiremock
```

## Keputusan penting M7-M8
- `CROSSREF_BASE_URL` ditambahkan ke Config (default Crossref) agar upload
  ber-DOI dapat diuji dengan wiremock; search source Crossref tetap M11.
- Upload tanpa DOI memakai metadata form; dengan DOI, field kosong diisi
  Crossref, field yang diisi pengguna tetap menang. DOI yang sudah ada di DB
  dipakai ulang id-nya.
- PDF hanya disajikan lewat id paper; hash file divalidasi 64 hex dan
  `abstract_only` ditolak dengan 404. Panel kutipan menampilkan chunk Markdown
  dan merender halaman PDF; sumber abstrak menyatakan tidak ada halaman.
- Chat hanya memuat chunk dari `collection_papers` koleksi terpilih, memakai
  `answer::answer_question` bersama, dan menyimpan hasil di job MySQL.
  Riwayat chat sementara dikirim klien (maks 3 turn) sampai M9.
- Semua teks eksternal/model dirender dengan `textContent`.
- Simpan/unggah PDF masih sinkron (tanpa job id); search dan chat memakai job.

## Masalah terbuka / langkah berikutnya
- M9: nyimpan riwayat per koleksi, halaman `/riwayat`, tombol jalankan ulang,
  ekspor sitasi APA/IEEE/BibTeX.
- M10: tabel perbandingan 2-8 paper + ekspor CSV/Markdown.
- M11: Crossref, Semantic Scholar, arXiv, PubMed, Europe PMC, DOAJ sebagai
  sumber search (saat ini OpenAlex saja).
- README.md belum ada. `/riwayat` belum dirutekan (menunggu M9).
- Linker MSVC tidak ada; toolchain GNU via `rustup override`; jalankan cargo
  dari dalam `citeseek/`.
