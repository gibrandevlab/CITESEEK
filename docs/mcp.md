# Server MCP CiteSeek (mode headless)

CiteSeek dapat berjalan sebagai server [Model Context Protocol (MCP)](https://modelcontextprotocol.io/)
lewat transport **stdio**, memakai binary standalone yang sama dengan mode web
UI. Gunakan artefak rilis standalone (`citeseek-v<versi>-windows-x64.exe` /
`citeseek-v<versi>-linux-x86_64`), bukan `app.exe` atau binary di folder
instalasi desktop.

Daftar tool, nama, deskripsi, JSON Schema input/output, serta anotasi
read-only/destructive **diturunkan langsung dari capability registry** di
`citeseek/src/capabilities/`. Tidak ada daftar tool tulisan tangan: menambah
capability baru di registry (dengan `EXPOSE_MCP = Some(true)`) otomatis
menambah MCP tool.

- Capability terdaftar: **40** (semuanya `expose_mcp = true`).
- MCP tool yang diekspos: **40** (6 di antaranya `destructive` → diberi
  `destructiveHint: true`, `readOnlyHint: false`).
- Crate MCP: **`rmcp` v3.16.0** dengan feature `server` (default) + `transport-io`.
- JSON Schema: **`schemars` v1.2.3** (versi yang sama dengan registry).

## Menjalankan mode headless

```
citeseek --mcp
```

- Transport: stdio. **stdout hanya untuk protokol MCP**; seluruh log dan
  diagnostik dialihkan ke **stderr** agar tidak merusak aliran JSON-RPC.
- **Tidak** membuka web UI dan **tidak** membuka browser (crate `open` tidak
  dipanggil pada jalur ini).
- Database `citeseek.db` dibuka sama seperti mode web. Lokasi data mengikuti
  env `DATA_DIR`, atau default per-user bila tidak diset.

Artefak rilis standalone (unduh dari GitHub Releases):

- Windows: `citeseek-v<versi>-windows-x64.exe`
- Linux: `citeseek-v<versi>-linux-x86_64`

Path binary hasil build Cargo lokal (untuk pengembangan):

- Windows: `target\release\citeseek.exe`
- macOS/Linux: `target/release/citeseek`

Saat pengembangan, gunakan `target\debug\citeseek.exe` (Windows) atau
`target/debug/citeseek` (macOS/Linux).

### `--mcp-http` (sengaja dilewati)

Opsi `--mcp-http` **tidak diimplementasikan**. `rmcp` memang punya transport
`transport-streamable-http-server`, tetapi mengaktifkannya menarik beberapa
dependency baru (`http`, `http-body`, `http-body-util`, `bytes`, `sse-stream`,
`tower`, `rand`) dan menuntut perakitan service HTTP + middleware token
tersendiri. Karena tidak "mudah" dan sifatnya opsional, mode ini dilewati. Bila
perlu akses jaringan, jalankan `citeseek --mcp` (stdio) di belakang wrapper
lokal yang menambahkan token.

## Konflik instance (GUI + headless)

Temuan (tanpa perubahan mekanisme baru):

- Store CiteSeek hanyalah satu file SQLite di `DATA_DIR/citeseek.db`, dibuka
  dengan journal mode default (rollback), `foreign_keys(true)`, dan pool
  maksimum 5 koneksi. Tidak ada mode WAL maupun `busy_timeout` eksplisit.
- SQLite mengizinkan file yang sama dibuka oleh beberapa proses. Pembacaan
  bersamaan aman. Untuk **penulisan bersamaan**, penulis kedua dapat gagal
  dengan error `database is locked` (SQLITE_BUSY) — **bukan** korupsi data,
  karena SQLite memakai penguncian file.
- Kedua proses juga menjalankan migrasi saat startup, sehingga startup
  bersamaan dapat saling berebut kunci.

Perilaku aman yang berlaku sekarang: tidak ada korupsi data; kegagalan muncul
sebagai error yang jelas ("database is locked") melalui `AppError::Database`
(HTTP 500 di mode web, atau error tool di mode MCP). Rekomendasi praktis:
jangan menulis berat dari GUI dan proses headless secara bersamaan; bila perlu,
arahkan proses headless ke `DATA_DIR` terpisah.

## Menambah capability baru (langkah 1-2-3)

1. **Definisikan capability** di `citeseek/src/capabilities/<modul>.rs`:
   implementasikan trait `Capability` dengan `NAME`, `DESCRIPTION`, `Input`
   (`serde::Deserialize + JsonSchema`), `Output` (`serde::Serialize + JsonSchema`),
   serta const metadata:

   ```rust
   pub struct ContohAksi;

   #[async_trait]
   impl Capability for ContohAksi {
       type Input = ContohInput;
       type Output = ContohOutput;

       const NAME: &'static str = "contoh.aksi";
       const DESCRIPTION: &'static str = "Deskripsi singkat untuk klien MCP.";
       const READ_ONLY: bool = true;          // baca saja?
       const DESTRUCTIVE: bool = false;       // menghapus/menimpa permanen?
       const EXPOSE_MCP: Option<bool> = Some(true); // tampil sebagai MCP tool
       const INTERNAL: Option<bool> = Some(false);

       async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
           // ...
       }
   }
   ```

2. **Daftarkan** di `registry()` (`citeseek/src/capabilities/mod.rs`) sebagai
   `entry::<ContohAksi>(). Setiap capability **wajib** menetapkan tepat satu
   dari `expose_mcp = true` atau `internal = true`; test
   `every_capability_explicitly_declares_expose_mcp_or_internal` akan gagal
   bila tidak.

3. **(Opsional) Adapter HTTP tipis.** Bila capability punya route HTTP, buat
   handler yang hanya memanggil `Capability::run` dan mengembalikan JSON —
   tanpa logika bisnis. MCP tool-nya akan muncul otomatis dari langkah 1-2.

## Contoh konfigurasi klien MCP

Ganti `C:\Tools\CiteSeek\citeseek.exe` dengan path absolut binary standalone
yang sebenarnya. Di JSON Windows, backslash harus ditulis dua kali (`\\`).

### Konfigurasi umum (format `mcpServers`)

Berlaku untuk klien yang memakai format `mcpServers` seperti Claude Desktop,
Cursor, dan VS Code Copilot.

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

Jika memakai folder data CiteSeek selain default OS, tambahkan `env` di dalam
objek `citeseek`:

```json
{
  "mcpServers": {
    "citeseek": {
      "command": "C:\\Tools\\CiteSeek\\citeseek.exe",
      "args": ["--mcp"],
      "env": {
        "DATA_DIR": "D:\\CiteSeekData"
      }
    }
  }
}
```

Setelah klien dijalankan ulang, panggil tool `system.health`; hasil yang
diharapkan adalah `{"status":"ok"}`. Tool CiteSeek muncul sebagai
`mcp__citeseek__*`, misalnya `search_start` yang mengembalikan `job_id` lalu
dipantau dengan `jobs_get`.

### Claude Desktop

File konfigurasi (sumber: [MCP — Connect to local MCP servers](https://modelcontextprotocol.io/docs/2026-07-28/develop/connect-local-servers)):

- Windows: `%APPDATA%\Claude\claude_desktop_config.json`
- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`
- Linux: `~/.config/Claude/claude_desktop_config.json`

```json
{
  "mcpServers": {
    "citeseek": {
      "command": "C:\\path\\ke\\citeseek.exe",
      "args": ["--mcp"]
    }
  }
}
```

### VS Code

VS Code punya dua format konfigurasi yang berbeda (sumber:
[MCP configuration reference](https://code.visualstudio.com/docs/agents/reference/mcp-configuration)).

**(a) Copilot harness — format portabel `mcpServers`.** Taruh di
`.mcp.json` pada root workspace, atau di `$COPILOT_HOME/mcp-config.json`
(`~/.copilot/mcp-config.json`) untuk pemakaian lintas workspace.

```json
{
  "mcpServers": {
    "citeseek": {
      "type": "stdio",
      "command": "C:\\path\\ke\\citeseek.exe",
      "args": ["--mcp"]
    }
  }
}
```

**(b) Editor-managed (Local harness, deprecated).** Format lama dengan objek
`servers`, dipakai di `.vscode/mcp.json` atau `mcp.json` profil pengguna.

```json
{
  "servers": {
    "citeseek": {
      "type": "stdio",
      "command": "C:\\path\\ke\\citeseek.exe",
      "args": ["--mcp"]
    }
  }
}
```

> Catatan: format `servers` di `.vscode/mcp.json` menandai Local harness yang
> **deprecated** (akan dihapus Februari 2027). Untuk konfigurasi Copilot baru,
> utamakan format portabel `mcpServers`.

### DeepSeek Harness

DeepSeek Harness mengelola server MCP lewat plugin
`@deepseek-ai/dsh-mcp-client`, bukan file JSON `mcpServers`. Tambahkan baris
berikut ke patch profil atau bundle konfigurasi:

```yaml
- insert:
    - id: citeseek-mcp
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: citeseek
        transport: stdio
        command: 'C:\Tools\CiteSeek\citeseek.exe'
        args: ['--mcp']
        failOnStartupError: true
```

Setelah baris aktif, tool CiteSeek muncul sebagai `mcp__citeseek__*` dan dapat
diverifikasi dengan tool `system.health`.
