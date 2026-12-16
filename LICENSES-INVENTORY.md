# Inventaris dependensi, aset, dan layanan CiteSeek

Tanggal pemeriksaan: 2026-12-15.

Dokumen ini mencatat versi, identifier lisensi yang dilaporkan alat, URL aset,
dan perilaku koneksi yang terlihat di repositori. Ini inventaris fakta, bukan
kesimpulan atau nasihat hukum. Berkas `.env` tidak dibaca; pemeriksaan
konfigurasi dibatasi pada `.env.example`.

## Dependensi Rust

Diperiksa dari `citeseek/Cargo.toml` dan `Cargo.lock` menggunakan
`cargo-license 0.7.0`: `cargo license --manifest-path citeseek/Cargo.toml
--all-features --tsv`. Hasil berisi 270 baris: 269 dependensi dan satu paket
akar. Opsi untuk mengecualikan build atau dev dependencies tidak dipakai.
Hasil memuat paket transitif dan paket untuk semua fitur/target.
Baris `citeseek` adalah paket akar, bukan dependensi; metadata lisensinya
kosong di Cargo, sedangkan berkas [`LICENSE`](LICENSE) menyebut AGPL-3.0.

`PERIKSA` menandai metadata yang tidak terbatas pada MIT, Apache-2.0, BSD,
atau ISC, termasuk lisensi tambahan dalam ekspresi gabungan. Penanda ini hanya
klasifikasi teks identifier.

| Nama | Versi | Lisensi (metadata) | Penanda |
| --- | --- | --- | --- |
| aho-corasick | 1.1.5 | MIT OR Unlicense | **PERIKSA** |
| allocator-api2 | 0.2.22 | Apache-2.0 OR MIT |  |
| android_system_properties | 0.1.7 | Apache-2.0 OR MIT |  |
| anyhow | 1.0.105 | Apache-2.0 OR MIT |  |
| assert-json-diff | 2.0.2 | MIT |  |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT |  |
| autocfg | 1.5.2 | Apache-2.0 OR MIT |  |
| aws-lc-rs | 1.20.0 | (Apache-2.0 OR ISC) AND ISC |  |
| aws-lc-sys | 0.48.0 | (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) AND (Apache-2.0 OR ISC) AND Apache-2.0 AND BSD-3-Clause AND ISC AND MIT | **PERIKSA** |
| axum | 0.8.9 | MIT |  |
| axum-core | 0.5.6 | MIT |  |
| base16ct | 1.0.0 | Apache-2.0 OR MIT |  |
| base64 | 0.22.1 | Apache-2.0 OR MIT |  |
| base64 | 0.23.1 | Apache-2.0 OR MIT |  |
| base64ct | 1.8.3 | Apache-2.0 OR MIT |  |
| bitflags | 2.13.2 | Apache-2.0 OR MIT |  |
| block-buffer | 0.12.2 | Apache-2.0 OR MIT |  |
| bumpalo | 3.20.4 | Apache-2.0 OR MIT |  |
| byteorder | 1.5.1 | MIT OR Unlicense | **PERIKSA** |
| bytes | 1.12.2 | MIT |  |
| cc | 1.14.0 | Apache-2.0 OR MIT |  |
| cfg-if | 1.0.5 | Apache-2.0 OR MIT |  |
| cfg_aliases | 0.2.2 | MIT |  |
| chacha20 | 0.10.2 | Apache-2.0 OR MIT |  |
| citeseek | 0.1.0 | (tidak tercantum) | **PERIKSA** |
| cmake | 0.1.58 | Apache-2.0 OR MIT |  |
| cmov | 0.5.4 | Apache-2.0 OR MIT |  |
| const-oid | 0.10.3 | Apache-2.0 OR MIT |  |
| core-foundation | 0.10.1 | Apache-2.0 OR MIT |  |
| core-foundation-sys | 0.8.7 | Apache-2.0 OR MIT |  |
| core_detect | 1.0.0 | Apache-2.0 OR MIT |  |
| cpubits | 0.1.1 | Apache-2.0 OR MIT |  |
| cpufeatures | 0.3.2 | Apache-2.0 OR MIT |  |
| crc | 3.4.0 | Apache-2.0 OR MIT |  |
| crc-catalog | 2.5.0 | Apache-2.0 OR MIT |  |
| crossbeam-queue | 0.3.14 | Apache-2.0 OR MIT |  |
| crossbeam-utils | 0.8.23 | Apache-2.0 OR MIT |  |
| crypto-bigint | 0.7.12 | Apache-2.0 OR MIT |  |
| crypto-common | 0.2.2 | Apache-2.0 OR MIT |  |
| crypto-primes | 0.7.2 | Apache-2.0 OR MIT |  |
| ctutils | 0.4.9 | Apache-2.0 OR MIT |  |
| deadpool | 0.12.3 | Apache-2.0 OR MIT |  |
| deadpool-runtime | 0.1.4 | Apache-2.0 OR MIT |  |
| der | 0.8.3 | Apache-2.0 OR MIT |  |
| digest | 0.11.3 | Apache-2.0 OR MIT |  |
| displaydoc | 0.2.7 | Apache-2.0 OR MIT |  |
| dotenvy | 0.15.7 | MIT |  |
| dunce | 1.0.5 | Apache-2.0 OR CC0-1.0 OR MIT-0 | **PERIKSA** |
| either | 1.19.0 | Apache-2.0 OR MIT |  |
| encoding_rs | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause |  |
| equivalent | 1.0.3 | Apache-2.0 OR MIT |  |
| errno | 0.3.15 | Apache-2.0 OR MIT |  |
| event-listener | 5.4.2 | Apache-2.0 OR MIT |  |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |  |
| find-msvc-tools | 0.1.18 | Apache-2.0 OR MIT |  |
| fnv | 1.0.7 | Apache-2.0 OR MIT |  |
| foldhash | 0.2.0 | Zlib | **PERIKSA** |
| form_urlencoded | 1.2.3 | Apache-2.0 OR MIT |  |
| futures | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-channel | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-core | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-executor | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-intrusive | 0.5.0 | Apache-2.0 OR MIT |  |
| futures-io | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-macro | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-sink | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-task | 0.3.34 | Apache-2.0 OR MIT |  |
| futures-util | 0.3.34 | Apache-2.0 OR MIT |  |
| generic-array | 0.14.9 | MIT |  |
| getrandom | 0.2.17 | Apache-2.0 OR MIT |  |
| getrandom | 0.4.3 | Apache-2.0 OR MIT |  |
| h2 | 0.4.21 | MIT |  |
| hashbrown | 0.16.1 | Apache-2.0 OR MIT |  |
| hashbrown | 0.17.2 | Apache-2.0 OR MIT |  |
| hashlink | 0.11.1 | Apache-2.0 OR MIT |  |
| heck | 0.5.0 | Apache-2.0 OR MIT |  |
| hermit-abi | 0.5.3 | Apache-2.0 OR MIT |  |
| hex | 0.4.3 | Apache-2.0 OR MIT |  |
| hmac | 0.13.0 | Apache-2.0 OR MIT |  |
| http | 1.6.0 | Apache-2.0 OR MIT |  |
| http-body | 1.1.0 | MIT |  |
| http-body-util | 0.1.5 | MIT |  |
| httparse | 1.10.1 | Apache-2.0 OR MIT |  |
| httpdate | 1.0.4 | Apache-2.0 OR MIT |  |
| hybrid-array | 0.4.16 | Apache-2.0 OR MIT |  |
| hyper | 1.13.1 | MIT |  |
| hyper-rustls | 0.27.10 | Apache-2.0 OR ISC OR MIT |  |
| hyper-util | 0.1.22 | MIT |  |
| icu_collections | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_locale_core | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_normalizer | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_normalizer_data | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_properties | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_properties_data | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| icu_provider | 2.4.0 | Unicode-3.0 | **PERIKSA** |
| idna | 1.1.0 | Apache-2.0 OR MIT |  |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT |  |
| indexmap | 2.15.0 | Apache-2.0 OR MIT |  |
| ipnet | 2.12.3 | Apache-2.0 OR MIT |  |
| itoa | 1.0.19 | Apache-2.0 OR MIT |  |
| jni | 0.22.5 | Apache-2.0 OR MIT |  |
| jni-macros | 0.22.5 | Apache-2.0 OR MIT |  |
| jni-sys | 0.4.1 | Apache-2.0 OR MIT |  |
| jni-sys-macros | 0.4.1 | Apache-2.0 OR MIT |  |
| jobserver | 0.1.35 | Apache-2.0 OR MIT |  |
| js-sys | 0.3.107 | Apache-2.0 OR MIT |  |
| lazy_static | 1.5.1 | Apache-2.0 OR MIT |  |
| libc | 0.2.191 | Apache-2.0 OR MIT |  |
| linux-raw-sys | 0.12.1 | Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT | **PERIKSA** |
| litemap | 0.8.3 | Unicode-3.0 | **PERIKSA** |
| lock_api | 0.4.14 | Apache-2.0 OR MIT |  |
| log | 0.4.35 | Apache-2.0 OR MIT |  |
| lru-slab | 0.1.3 | Apache-2.0 OR MIT OR Zlib | **PERIKSA** |
| matchers | 0.2.0 | MIT |  |
| matchit | 0.8.4 | BSD-3-Clause AND MIT |  |
| memchr | 2.8.4 | MIT OR Unlicense | **PERIKSA** |
| mime | 0.3.18 | Apache-2.0 OR MIT |  |
| mio | 1.2.6 | MIT |  |
| multer | 3.1.0 | MIT |  |
| multiversion_no_op | 1.0.0 | Apache-2.0 OR MIT |  |
| nu-ansi-term | 0.50.3 | MIT |  |
| num-traits | 0.2.19 | Apache-2.0 OR MIT |  |
| num_cpus | 1.17.0 | Apache-2.0 OR MIT |  |
| once_cell | 1.21.4 | Apache-2.0 OR MIT |  |
| openssl-probe | 0.2.2 | Apache-2.0 OR MIT |  |
| parking | 2.2.1 | Apache-2.0 OR MIT |  |
| parking_lot | 0.12.5 | Apache-2.0 OR MIT |  |
| parking_lot_core | 0.9.12 | Apache-2.0 OR MIT |  |
| pem-rfc7468 | 1.0.0 | Apache-2.0 OR MIT |  |
| percent-encoding | 2.3.2 | Apache-2.0 OR MIT |  |
| pin-project-lite | 0.2.19 | Apache-2.0 OR MIT |  |
| pkcs1 | 0.8.0 | Apache-2.0 OR MIT |  |
| pkcs8 | 0.11.0 | Apache-2.0 OR MIT |  |
| pkg-config | 0.3.34 | Apache-2.0 OR MIT |  |
| potential_utf | 0.1.6 | Unicode-3.0 | **PERIKSA** |
| proc-macro2 | 1.0.107 | Apache-2.0 OR MIT |  |
| quick-xml | 0.42.0 | MIT |  |
| quinn | 0.11.12 | Apache-2.0 OR MIT |  |
| quinn-proto | 0.11.19 | Apache-2.0 OR MIT |  |
| quinn-udp | 0.5.16 | Apache-2.0 OR MIT |  |
| quote | 1.0.47 | Apache-2.0 OR MIT |  |
| r-efi | 6.0.0 | Apache-2.0 OR LGPL-2.1-or-later OR MIT | **PERIKSA** |
| rand | 0.10.4 | Apache-2.0 OR MIT |  |
| rand_core | 0.10.1 | Apache-2.0 OR MIT |  |
| rand_pcg | 0.10.3 | Apache-2.0 OR MIT |  |
| redox_syscall | 0.5.18 | MIT |  |
| regex | 1.13.2 | Apache-2.0 OR MIT |  |
| regex-automata | 0.4.19 | Apache-2.0 OR MIT |  |
| regex-syntax | 0.8.12 | Apache-2.0 OR MIT |  |
| reqwest | 0.13.5 | Apache-2.0 OR MIT |  |
| ring | 0.17.14 | Apache-2.0 AND ISC |  |
| rsa | 0.10.0 | Apache-2.0 OR MIT |  |
| rustc-hash | 2.1.4 | Apache-2.0 OR MIT |  |
| rustc_version | 0.4.1 | Apache-2.0 OR MIT |  |
| rustix | 1.1.6 | Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT | **PERIKSA** |
| rustls | 0.23.49 | Apache-2.0 OR ISC OR MIT |  |
| rustls-native-certs | 0.8.5 | Apache-2.0 OR ISC OR MIT |  |
| rustls-pki-types | 1.16.0 | Apache-2.0 OR MIT |  |
| rustls-platform-verifier | 0.7.1 | Apache-2.0 OR MIT |  |
| rustls-platform-verifier-android | 0.2.0 | Apache-2.0 OR MIT |  |
| rustls-webpki | 0.103.17 | ISC |  |
| rustversion | 1.0.23 | Apache-2.0 OR MIT |  |
| ryu | 1.0.23 | Apache-2.0 OR BSL-1.0 | **PERIKSA** |
| schannel | 0.1.31 | MIT |  |
| scopeguard | 1.2.0 | Apache-2.0 OR MIT |  |
| security-framework | 3.7.0 | Apache-2.0 OR MIT |  |
| security-framework-sys | 2.17.0 | Apache-2.0 OR MIT |  |
| semver | 1.0.28 | Apache-2.0 OR MIT |  |
| serde | 1.0.230 | Apache-2.0 OR MIT |  |
| serde_core | 1.0.230 | Apache-2.0 OR MIT |  |
| serde_derive | 1.0.230 | Apache-2.0 OR MIT |  |
| serde_json | 1.0.157 | Apache-2.0 OR MIT |  |
| serde_path_to_error | 0.1.20 | Apache-2.0 OR MIT |  |
| serde_urlencoded | 0.7.1 | Apache-2.0 OR MIT |  |
| serdect | 0.4.3 | Apache-2.0 OR MIT |  |
| sha1 | 0.11.0 | Apache-2.0 OR MIT |  |
| sha2 | 0.11.3 | Apache-2.0 OR MIT |  |
| sharded-slab | 0.1.7 | MIT |  |
| shlex | 2.0.1 | Apache-2.0 OR MIT |  |
| signal-hook-registry | 1.4.9 | Apache-2.0 OR MIT |  |
| signature | 3.0.0 | Apache-2.0 OR MIT |  |
| simd_cesu8 | 1.2.1 | Apache-2.0 OR MIT |  |
| simdutf8 | 0.1.5 | Apache-2.0 OR MIT |  |
| slab | 0.4.12 | MIT |  |
| smallvec | 1.16.6 | Apache-2.0 OR MIT |  |
| socket2 | 0.6.7 | Apache-2.0 OR MIT |  |
| spin | 0.9.9 | MIT |  |
| spki | 0.8.1 | Apache-2.0 OR MIT |  |
| sqlx | 0.9.1 | Apache-2.0 OR MIT |  |
| sqlx-core | 0.9.1 | Apache-2.0 OR MIT |  |
| sqlx-macros | 0.9.1 | Apache-2.0 OR MIT |  |
| sqlx-macros-core | 0.9.1 | Apache-2.0 OR MIT |  |
| sqlx-mysql | 0.9.1 | Apache-2.0 OR MIT |  |
| stable_deref_trait | 1.2.1 | Apache-2.0 OR MIT |  |
| subtle | 2.6.1 | BSD-3-Clause |  |
| syn | 2.0.119 | Apache-2.0 OR MIT |  |
| syn | 3.0.10 | Apache-2.0 OR MIT |  |
| sync_wrapper | 1.0.3 | Apache-2.0 |  |
| synstructure | 0.14.0 | MIT |  |
| system-configuration | 0.8.0 | Apache-2.0 OR MIT |  |
| system-configuration-sys | 0.6.0 | Apache-2.0 OR MIT |  |
| tempfile | 3.27.0 | Apache-2.0 OR MIT |  |
| thiserror | 2.0.21 | Apache-2.0 OR MIT |  |
| thiserror-impl | 2.0.21 | Apache-2.0 OR MIT |  |
| thread_local | 1.1.10 | Apache-2.0 OR MIT |  |
| tinystr | 0.8.5 | Unicode-3.0 | **PERIKSA** |
| tinyvec | 1.13.3 | Apache-2.0 OR MIT OR Zlib | **PERIKSA** |
| tokio | 1.54.2 | MIT |  |
| tokio-macros | 2.7.2 | MIT |  |
| tokio-rustls | 0.26.6 | Apache-2.0 OR MIT |  |
| tokio-stream | 0.1.19 | MIT |  |
| tokio-util | 0.7.20 | MIT |  |
| tower | 0.5.3 | MIT |  |
| tower-http | 0.6.11 | MIT |  |
| tower-layer | 0.3.3 | MIT |  |
| tower-service | 0.3.3 | MIT |  |
| tracing | 0.1.45 | MIT |  |
| tracing-attributes | 0.1.32 | MIT |  |
| tracing-core | 0.1.37 | MIT |  |
| tracing-log | 0.2.0 | MIT |  |
| tracing-subscriber | 0.3.24 | MIT |  |
| try-lock | 0.2.5 | MIT |  |
| typenum | 1.20.1 | Apache-2.0 OR MIT |  |
| unicode-ident | 1.0.27 | (Apache-2.0 OR MIT) AND Unicode-3.0 | **PERIKSA** |
| untrusted | 0.9.0 | ISC |  |
| url | 2.5.9 | Apache-2.0 OR MIT |  |
| utf8_iter | 1.1.0 | Apache-2.0 OR MIT |  |
| utf_types | 1.0.0 | Apache-2.0 OR MIT |  |
| uuid | 1.29.3 | Apache-2.0 OR MIT |  |
| valuable | 0.1.1 | MIT |  |
| version_check | 0.9.5 | Apache-2.0 OR MIT |  |
| want | 0.3.2 | MIT |  |
| wasi | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT | **PERIKSA** |
| wasm-bindgen | 0.2.130 | Apache-2.0 OR MIT |  |
| wasm-bindgen-futures | 0.4.80 | Apache-2.0 OR MIT |  |
| wasm-bindgen-macro | 0.2.130 | Apache-2.0 OR MIT |  |
| wasm-bindgen-macro-support | 0.2.130 | Apache-2.0 OR MIT |  |
| wasm-bindgen-shared | 0.2.130 | Apache-2.0 OR MIT |  |
| wasm-streams | 0.5.0 | Apache-2.0 OR MIT |  |
| web-sys | 0.3.107 | Apache-2.0 OR MIT |  |
| web-time | 1.1.0 | Apache-2.0 OR MIT |  |
| webpki-root-certs | 1.0.12 | CDLA-Permissive-2.0 | **PERIKSA** |
| windows-link | 0.2.1 | Apache-2.0 OR MIT |  |
| windows-link | 0.100.0 | Apache-2.0 OR MIT |  |
| windows-link | 0.101.0 | Apache-2.0 OR MIT |  |
| windows-registry | 0.101.0 | Apache-2.0 OR MIT |  |
| windows-result | 0.101.0 | Apache-2.0 OR MIT |  |
| windows-strings | 0.101.0 | Apache-2.0 OR MIT |  |
| windows-sys | 0.52.0 | Apache-2.0 OR MIT |  |
| windows-sys | 0.61.2 | Apache-2.0 OR MIT |  |
| windows-targets | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_aarch64_gnullvm | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_aarch64_msvc | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_i686_gnu | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_i686_gnullvm | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_i686_msvc | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_x86_64_gnu | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_x86_64_gnullvm | 0.52.6 | Apache-2.0 OR MIT |  |
| windows_x86_64_msvc | 0.52.6 | Apache-2.0 OR MIT |  |
| wiremock | 0.6.5 | Apache-2.0 OR MIT |  |
| writeable | 0.6.4 | Unicode-3.0 | **PERIKSA** |
| yoke | 0.8.4 | Unicode-3.0 | **PERIKSA** |
| yoke-derive | 0.8.4 | Unicode-3.0 | **PERIKSA** |
| zerofrom | 0.1.8 | Unicode-3.0 | **PERIKSA** |
| zerofrom-derive | 0.1.8 | Unicode-3.0 | **PERIKSA** |
| zeroize | 1.9.2 | Apache-2.0 OR MIT |  |
| zerotrie | 0.2.5 | Unicode-3.0 | **PERIKSA** |
| zerovec | 0.11.9 | Unicode-3.0 | **PERIKSA** |
| zerovec-derive | 0.11.7 | Unicode-3.0 | **PERIKSA** |
| zmij | 1.0.23 | MIT |  |

## Dependensi Python

`pip-licenses 6.0.2` dijalankan dalam virtual environment terisolasi yang
dibuat dari `citeseek/requirements.txt`, beserta semua dependensi transitif
yang terpasang. Lingkungan tersebut juga memuat `pip-licenses` dan dependensi
alat pelaporan; paket alat itu tercatat dalam tabel karena terpasang di venv,
bukan karena tercantum di `requirements.txt`.

`PERIKSA` menandai metadata yang tidak terbatas pada MIT, Apache-2.0, BSD,
atau ISC.

| Nama | Versi | Lisensi (metadata) | Penanda |
| --- | --- | --- | --- |
<!-- PYTHON_LICENSE_TABLE -->

## Aset front-end

| Aset | Versi / URL pemuatan | Lisensi / catatan |
| --- | --- | --- |
| PDF.js (`pdf.min.js`) | `pdfjs-dist@3.11.174`, `https://cdn.jsdelivr.net/npm/pdfjs-dist@3.11.174/build/pdf.min.js` | Apache-2.0; [berkas LICENSE versi 3.11.174](https://raw.githubusercontent.com/mozilla/pdf.js/v3.11.174/LICENSE) |
| PDF.js worker | `pdfjs-dist@3.11.174`, `https://cdn.jsdelivr.net/npm/pdfjs-dist@3.11.174/build/pdf.worker.min.js` | Apache-2.0; versi sama dengan skrip utama |
| Figtree | CSS `https://fonts.googleapis.com/css2?family=Figtree:wght@400;600&display=swap`; berkas font disajikan Google Fonts | SIL Open Font License 1.1; [OFL.txt Figtree](https://raw.githubusercontent.com/google/fonts/main/ofl/figtree/OFL.txt). Versi font tidak dipatok di HTML. |
| Ikon navigasi | SVG inline di halaman HTML lokal | Tidak ada paket ikon atau CDN ikon yang dirujuk; asal/licensing SVG tidak memiliki atribusi eksplisit di berkas HTML. |
| CSS lokal | `citeseek/static/tokens.css` dan CSS inline di halaman | Tidak dimuat dari CDN. |
| Skrip/CSS CDN lain | Tidak ditemukan selain dua skrip PDF.js dan stylesheet Google Fonts di atas | Skrip halaman lainnya inline/lokal. |

## Layanan eksternal yang dipanggil kode

Base URL di bawah adalah nilai default dari `.env.example`/kode; variabel
`*_BASE_URL` dapat menggantinya. Jeda adalah interval minimum per klien yang
dinyatakan kode, bukan klaim tentang batas layanan penyedia. Retry sumber
umumnya sampai 3 kali setelah respons 429/5xx, dengan jeda eksponensial
berawal dari 500 ms; timeout klien sumber umumnya 20 detik.

| Layanan | Base URL dan endpoint kode | Dokumentasi | Ketentuan / penggunaan | Jeda/batas dalam kode | API key |
| --- | --- | --- | --- | --- | --- |
| OpenAlex | `https://api.openalex.org`; `GET /works` | [API overview](https://docs.openalex.org/how-to-use-the-api/api-overview) | [Terms](https://openalex.org/terms) | 100 ms antarpanggilan (maksimal sekitar 10 permintaan/detik per klien); retry 429/5xx | Opsional; `OPENALEX_API_KEY` dikirim sebagai parameter `api_key` |
| Crossref | `https://api.crossref.org`; `GET /works` dan `GET /works/{doi}` | [REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/), [access/authentication](https://www.crossref.org/documentation/retrieve-metadata/rest-api/access-and-authentication/) | [Crossref terms URL](https://www.crossref.org/terms/) (URL ini dapat mengarahkan ke informasi terms keanggotaan) | Pencarian: 334 ms jika `CONTACT_EMAIL` diisi, 1 detik jika kosong. Pencarian memiliki retry 429/5xx. Lookup DOI saat unggah memakai jalur berbeda tanpa limiter per-source. | Tidak ada API key; email kontak dapat dikirim sebagai `mailto` dan User-Agent |
| Semantic Scholar | `https://api.semanticscholar.org`; `GET /graph/v1/paper/search` | [Academic Graph API docs](https://api.semanticscholar.org/api-docs/), [overview](https://www.semanticscholar.org/product/api) | Halaman API menyebut autentikasi dan rate limit; terms penggunaan khusus API tidak dipastikan pada pemeriksaan ini | 1 detik antarpanggilan; retry 429/5xx | Opsional; `SEMANTIC_SCHOLAR_API_KEY` dikirim di header `x-api-key` |
| arXiv | `https://export.arxiv.org`; `GET /api/query` | [API access](https://info.arxiv.org/help/api/index.html) | [API Terms of Use](https://info.arxiv.org/help/api/tou.html) | 3 detik antarpanggilan; retry 429/5xx | Tidak |
| PubMed / NCBI E-utilities | `https://eutils.ncbi.nlm.nih.gov`; `/entrez/eutils/esearch.fcgi` dan `/entrez/eutils/efetch.fcgi` | [E-utilities documentation](https://www.ncbi.nlm.nih.gov/books/NBK25501/) | [NCBI data usage policies](https://www.ncbi.nlm.nih.gov/home/about/policies/) | 334 ms tanpa key (sekitar 3 permintaan/detik), 100 ms dengan key (10/detik); limiter berlaku untuk ESearch dan EFetch; retry 429/5xx | Opsional; `NCBI_API_KEY` sebagai parameter `api_key` |
| Europe PMC | `https://www.ebi.ac.uk`; `GET /europepmc/webservices/rest/search` | [RESTful Web Service](https://europepmc.org/RestfulWebService) | [Europe PMC About](https://europepmc.org/About); halaman tidak dapat diverifikasi lewat pengambilan web pada tanggal pemeriksaan | 200 ms antarpanggilan (sekitar 5/detik); retry 429/5xx | Tidak |
| DOAJ | `https://doaj.org`; `GET /api/search/articles/{query}` | [API v3 docs](https://doaj.org/api/v3/docs) (docs menyebut v3 sebagai versi lama; route kode tidak memuat `/v3`) | [Terms and conditions](https://doaj.org/terms/) | 500 ms antarpanggilan (sekitar 2/detik); retry 429/5xx | Tidak dikirim kode; API DOAJ mendokumentasikan key untuk akses tertentu |
| LLM OpenAI-compatible | Default `https://api.openai.com/v1`; `POST /chat/completions`. Provider lain dapat dipilih melalui `LLM_BASE_URL`. | [OpenAI API reference](https://platform.openai.com/docs/api-reference) | [OpenAI Services Agreement](https://openai.com/policies/services-agreement/); untuk konsumen, [Terms of Use](https://openai.com/policies/terms-of-use/) | Tidak ada rate limiter waktu; semaphore membatasi 3 request bersamaan; timeout 180 detik; tidak ada retry di klien ini | Kode mengirim Bearer key bila tersedia. Konfigurasi aplikasi meminta `LLM_API_KEY` atau `OPENROUTER_API_KEYS` |
| OpenRouter (opsional) | Tidak menjadi default; hanya dipanggil jika operator mengatur base URL ke endpoint OpenRouter. Endpoint OpenAI-compatible lazimnya `https://openrouter.ai/api/v1`. | [API reference](https://openrouter.ai/docs/api-reference/overview) | [Terms of Service](https://openrouter.ai/terms) | Mengikuti batas semaphore LLM/embedding aplikasi, bukan rate limiter per-provider | `OPENROUTER_API_KEYS` dapat menjadi pool Bearer key bersama LLM dan embedding |
| Embedding OpenAI-compatible / Ollama lokal | Default `http://localhost:11434/v1`; `POST /embeddings`. Endpoint dapat diganti melalui `EMBED_BASE_URL`. | [Ollama OpenAI compatibility](https://docs.ollama.com/api/openai-compatibility) | Ollama server lokal: [lisensi proyek](https://github.com/ollama/ollama/blob/main/LICENSE); untuk provider cloud, terms mengikuti endpoint yang dipilih | Tidak ada rate limiter waktu; maksimal 3 request bersamaan, 32 input per batch; timeout 120 detik; tidak ada retry di klien ini | `EMBED_API_KEY` opsional; pool `OPENROUTER_API_KEYS` mengambil prioritas jika disetel |
| DOI resolver | Tautan `https://doi.org/{doi}` dibuat untuk navigasi/browser dan sitasi; bukan endpoint pencarian server-side | [DOI resolution documentation](https://www.doi.org/the-identifier/what-is-a-doi/) | Halaman terms penggunaan resolver tidak dipastikan pada pemeriksaan ini | Tidak ada limiter atau retry aplikasi untuk klik tautan browser | Tidak |
| Unduhan PDF dari metadata paper | URL `pdf_url` yang dikembalikan penyedia metadata atau disimpan dari paper; host tidak tetap. Kode menerima HTTP/HTTPS. | Tidak ada satu dokumentasi karena host bergantung pada URL setiap paper | Syarat tiap host/penerbit tidak dapat ditentukan dari kode | Tidak ada limiter/retry per-host; timeout HTTP umum 120 detik; ukuran dibatasi 50 MiB | Tidak ada key aplikasi yang ditambahkan |

Kode tidak memiliki klien Unpaywall dan tidak memanggil API Unpaywall. URL PDF
yang disediakan sumber dipakai langsung jika tersedia, tanpa memastikan bahwa
URL itu berasal dari Unpaywall.

## Model default yang disebut repositori

| Lokasi | Nama persis | Fakta konfigurasi |
| --- | --- | --- |
| `citeseek/.env.example` dan default di `citeseek/src/config.rs` | `bge-m3` | Nilai `EMBED_MODEL` default; README juga menyebut nama ini untuk Ollama lokal |
| `citeseek/.env.example` | `LLM_MODEL=` (kosong) | Tidak menetapkan nama model LLM default |
| Kode produksi | Tidak ada nama model LLM bawaan | `LLM_MODEL` harus dipasok konfigurasi; `test-model` hanya muncul sebagai fixture tes |

## Asal `scaffold/prompts.py`

`git log --follow -- scaffold/prompts.py` menunjukkan file ditambahkan pada
commit `69b5b00` ("milestone 1: skeleton with config, errors, and GET /").
Docstring dan komentar di file menjelaskan tahap prompt serta perilakunya,
tetapi tidak menyebut proyek, URL, atau sumber salinan. Riwayat dan komentar
lokal itu tidak memastikan apakah teks pernah disalin atau diadaptasi dari
repositori/proyek lain.

## Perangkat lunak pendukung yang disebut README

| Perangkat lunak | Versi yang disebut | Lisensi proyek/perangkat lunak | Catatan sumber |
| --- | --- | --- | --- |
| Rust + Cargo | Rust stable; nomor versi tidak dipatok | MIT OR Apache-2.0 untuk proyek resmi Rust | [Rust licensing](https://www.rust-lang.org/policies/licenses) |
| MySQL Server | MySQL 8 | Community Edition: GPL-2.0; pilihan komersial juga tersedia | [MySQL licensing](https://www.mysql.com/about/legal/licensing/) |
| Python | Python 3; nomor versi tidak dipatok | Python Software Foundation License (PSF); versi Python yang dipakai tidak dipatok | [Python license history](https://docs.python.org/3/license.html) |
| Ollama | Tidak dipatok; opsional untuk embedding lokal | MIT pada repositori Ollama | [Ollama LICENSE](https://github.com/ollama/ollama/blob/main/LICENSE) |
| Docker CLI / container runtime | Tidak ada versi yang disebut; perintah contoh README memakai `docker exec` untuk MySQL | Lisensi bergantung pada produk: Docker Engine berlisensi Apache-2.0; Docker Desktop tunduk pada ketentuan Docker | [Docker terms](https://www.docker.com/legal/docker-terms-service/); README tidak menyatakan Docker sebagai prasyarat aplikasi |
| Server LLM dan embedding lain | Tidak ada versi atau produk wajib yang disebut | Bergantung pada layanan/provider atau model yang dipilih | README menyebut endpoint OpenAI-compatible, termasuk OpenAI/OpenRouter sebagai contoh |

README meminta Rust stable + Cargo, MySQL 8, dan Python 3. Ollama dinyatakan
opsional; Docker hanya muncul dalam contoh perintah setup MySQL.

## Perlu dicek manusia

- Lisensi bertanda `PERIKSA`, termasuk ekspresi lisensi alternatif/komposit,
  lisensi Unicode, Zlib, Unlicense, CDLA-Permissive, LGPL, dan metadata kosong,
  perlu diperiksa terhadap berkas lisensi upstream yang tepat.
- `cargo-license` melaporkan metadata lisensi paket akar `citeseek` kosong;
  berkas root `LICENSE` menyebut AGPL-3.0.
- `pymupdf4llm`, PyMuPDF, dan dependency turunannya memiliki metadata yang
  tercantum di tabel; periksa berkas lisensi upstream jika diperlukan untuk
  memastikan teks dan kondisi yang berlaku pada versi terpasang.
- Versi font Figtree tidak dikunci dalam HTML; versi aktual yang disajikan
  Google Fonts dapat berubah. Lisensi ikon SVG inline tidak memiliki atribusi
  eksplisit dalam berkas halaman.
- Model `bge-m3` tidak memiliki file model atau metadata lisensi model di repo.
  Model LLM tidak ditentukan; lisensi model/provider mengikuti pilihan runtime.
- Endpoint OpenAI-compatible dapat diarahkan ke provider lain. Base URL,
  dokumentasi, terms, kebijakan penyimpanan data, lisensi model, dan konfigurasi
  key untuk provider yang dipilih perlu diperiksa oleh operator.
- Syarat untuk URL PDF dinamis bergantung pada host/penerbit dan dokumen
  individual; URL yang dikembalikan API tidak mengidentifikasi lisensi konten.
- Sumber eksternal yang halaman terms-nya tidak terverifikasi di pemeriksaan
  ini: Europe PMC, DOI resolver, dan ketentuan khusus API Semantic Scholar.
  Crossref memiliki URL terms yang mengarahkan ke informasi membership terms.
- Route DOAJ di kode tidak menyertakan segmen `/v3`, sementara tautan
  dokumentasi resmi mengarah ke dokumentasi v3 yang menyebut v4 sebagai versi
  baru; perlu dipastikan route API yang berlaku untuk konfigurasi target.
- Log Git dan komentar lokal `scaffold/prompts.py` tidak membuktikan asal teks
  di luar repositori; bandingkan dengan sumber eksternal bila provenance harus
  dipastikan.
- Versi patch dan produk tepat untuk Rust/Cargo, Python, MySQL, Ollama, dan
  Docker tidak ditetapkan README; Docker licensing juga bergantung pada apakah
  yang dipakai Docker Engine atau Docker Desktop.
