# Inventarisasi Route HTTP & Capability CiteSeek

Dokumen ini memetakan seluruh route HTTP aplikasi ke capability terpusat di `citeseek/src/capabilities/`.

Kategori:
- `read`: Operasi baca tanpa efek samping mutasi state.
- `write`: Operasi yang mengubah state atau memulai pekerjaan latar belakang.
- `destructive`: Operasi penghapusan permanen.
- `internal-UI-only`: Route khusus antarmuka web (HTML, aset statis, SSE tampilan).

## Daftar Route HTTP

| Path | Method | Capability Diusulkan | Kategori | Status Migrasi |
| :--- | :--- | :--- | :--- | :--- |
| `/` | `GET` | — | `internal-UI-only` | internal |
| `/chat` | `GET` | — | `internal-UI-only` | internal |
| `/koleksi` | `GET` | — | `internal-UI-only` | internal |
| `/riwayat` | `GET` | — | `internal-UI-only` | internal |
| `/pengaturan-ai` | `GET` | — | `internal-UI-only` | internal |
| `/logo.png` | `GET` | — | `internal-UI-only` | internal |
| `/static/pdfjs/web/viewer.html` | `GET` | — | `internal-UI-only` | internal |
| `/static/{*path}` | `GET` | — | `internal-UI-only` | internal |
| `/api/search/stream` | `POST` | — | `internal-UI-only` (SSE tampilan) | internal |
| `/api/search` | `POST` | `search.start` | `write` | dimigrasi |
| `/api/embedding/status` | `GET` | `embedding.status` | `read` | dimigrasi |
| `/api/embedding/provider` | `GET` | `embedding.provider.get` | `read` | dimigrasi |
| `/api/embedding/provider` | `PUT` | `embedding.provider.set` | `write` | dimigrasi |
| `/api/embedding/model/download` | `POST` | `embedding.model.download` | `write` | dimigrasi |
| `/api/embedding/model/cancel` | `POST` | `embedding.model.cancel` | `write` | dimigrasi |
| `/api/embedding/model/activate` | `POST` | `embedding.model.activate` | `write` | dimigrasi |
| `/api/embedding/model` | `DELETE` | `embedding.model.delete` | `destructive` | dimigrasi |
| `/api/embedding/ollama/detect` | `POST` | `embedding.ollama.detect` | `read` | dimigrasi |
| `/api/embedding/index/rebuild` | `POST` | `embedding.index.rebuild` | `write` | dimigrasi |
| `/api/health` | `GET` | `system.health` | `read` | dimigrasi |
| `/api/jobs/{id}` | `GET` | `jobs.get` | `read` | dimigrasi |
| `/api/settings/workspace` | `GET` | `settings.workspace.get` | `read` | dimigrasi |
| `/api/settings/workspace` | `PUT` | `settings.workspace.update` | `write` | dimigrasi |
| `/api/collections` | `GET` | `collections.list` | `read` | dimigrasi |
| `/api/collections` | `POST` | `collections.create` | `write` | dimigrasi |
| `/api/collections/{id}` | `PATCH` | `collections.rename` | `write` | dimigrasi |
| `/api/collections/{id}` | `DELETE` | `collections.delete` | `destructive` | dimigrasi |
| `/api/collections/{id}/papers` | `GET` | `collections.papers.list` | `read` | dimigrasi |
| `/api/collections/{id}/papers` | `POST` | `collections.papers.save` | `write` | dimigrasi |
| `/api/collections/{id}/papers/{paper_id}` | `DELETE` | `collections.papers.remove` | `destructive` | dimigrasi |
| `/api/collections/{id}/upload` | `POST` | `collections.papers.upload` | `write` | dimigrasi |
| `/api/collections/{id}/compare` | `POST` | `collections.compare` | `write` | dimigrasi |
| `/api/chat` | `POST` | `chat.start` | `write` | dimigrasi |
| `/api/history` | `GET` | `history.list` | `read` | dimigrasi |
| `/api/sessions` | `GET` | `sessions.list` | `read` | dimigrasi |
| `/api/sessions/{id}` | `GET` | `sessions.get` | `read` | dimigrasi |
| `/api/sessions/{id}` | `DELETE` | `sessions.delete` | `destructive` | dimigrasi |
| `/api/sessions/{id}` | `PATCH` | `sessions.rename` | `write` | dimigrasi |
| `/api/export/citations` | `GET` | `export.citations` | `read` | dimigrasi |
| `/api/papers/{id}/pdf` | `GET` | `papers.pdf.get` | `read` | dimigrasi |
| `/api/collections/{collection_id}/documents/{doc_id}/pdf` | `GET` | `collections.papers.pdf.get` | `read` | dimigrasi |
| `/api/ai/providers` | `GET` | `ai.providers.list` | `read` | dimigrasi |
| `/api/ai/providers` | `POST` | `ai.providers.create` | `write` | dimigrasi |
| `/api/ai/providers/{id}` | `PATCH` | `ai.providers.update` | `write` | dimigrasi |
| `/api/ai/providers/{id}` | `DELETE` | `ai.providers.delete` | `destructive` | dimigrasi |
| `/api/ai/providers/{id}/keys` | `POST` | `ai.keys.add` | `write` | dimigrasi |
| `/api/ai/keys/{id}` | `PATCH` | `ai.keys.update` | `write` | dimigrasi |
| `/api/ai/keys/{id}` | `DELETE` | `ai.keys.delete` | `destructive` | dimigrasi |
| `/api/ai/test` | `POST` | `ai.test` | `read` | dimigrasi |

## Ringkasan Sesi Ini
- **Total route HTTP**: 49 (9 `internal-UI-only`, 40 dimigrasi ke `capabilities/`, 0 belum dimigrasi).
- **Arsitektur Registry**: Pendaftaran terpusat melalui satu array/daftar modul di `capabilities::registry()` (memakai helper generik `entry::<Cap>()`) dipilih karena paling sederhana, type-safe tanpa dependensi proc-macro/linker tambahan, dan menjamin `all()` serta `invoke()` memakai sumber kebenaran tunggal. Setiap capability wajib menetapkan `expose_mcp` atau `internal` secara eksplisit.
- **Status akhir**: Seluruh 40 route yang dapat dimigrasi telah dipindahkan ke registry; setiap HTTP handler kini menjadi thin adapter tipis yang mendelegasikan logika bisnis ke capability terkait. Route `internal-UI-only` (HTML, aset statis, dan SSE `/api/search/stream`) sengaja tidak disentuh. Route `/api/health` tetap ditangani di `lib.rs` karena handler-nya berada di file tersebut yang berada di luar cakupan perubahan; capability `system.health` tetap terdaftar dan keluarannya sudah identik (`{"status":"ok"}`).
