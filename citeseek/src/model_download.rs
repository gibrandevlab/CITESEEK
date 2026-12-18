// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! On-demand native embedding model download and management.
//!
//! The model is *not* bundled with the installer. It is downloaded from
//! Hugging Face into `dirs::data_dir()/CiteSeek/models/<model>/` (override with
//! `CITESEEK_MODELS_DIR`), with progress, cancellation, HTTP Range resume, a
//! `.part` file renamed only after size and streaming SHA-256 verification, and
//! explicit handling of network errors and a full disk.
//!
//! The expected files, sizes, checksums, and commit revision are pinned in
//! [`bge_m3_spec`]. `CITESEEK_HF_ENDPOINT` overrides the Hugging Face endpoint
//! (default `https://huggingface.co`) for mirrors and tests.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::embedding_provider::ProviderKind;
use crate::errors::AppError;
use crate::index_meta::{self, IndexStatus};

/// Model identity. Keeping `bge-m3` as the id means vectors written while
/// Ollama and while the native backend share the same logical model name.
pub const NATIVE_MODEL_ID: &str = "bge-m3";
pub const NATIVE_MODEL_DIMENSION: usize = 1024;
/// `quantize_config.json` at the pinned revision uses `QInt8` weights.
pub const NATIVE_MODEL_QUANTIZATION: &str = "int8";
pub const BGE_M3_REPO: &str = "Xenova/bge-m3";
/// Pinned commit of `Xenova/bge-m3`, taken from the `sha` field of
/// `GET https://huggingface.co/api/models/Xenova/bge-m3` and verified 2026-12-18.
pub const BGE_M3_REVISION: &str = "4de13258303883538bd53b696b452bf8099f0858";
pub const DEFAULT_HF_ENDPOINT: &str = "https://huggingface.co";
pub const PROVIDER_SETTING_KEY: &str = "embedding_provider";

const MAX_DOWNLOAD_ATTEMPTS: usize = 3;
const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFileSpec {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Identity of one downloadable embedding model. Both files are verified
/// before the model is considered ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub repo: String,
    pub revision: String,
    pub quantization: String,
    pub files: Vec<ModelFileSpec>,
    pub dim: usize,
}

/// The pinned `Xenova/bge-m3` ONNX model (MIT).
///
/// Verified 2026-12-18 against the Hugging Face API at revision
/// `4de13258303883538bd53b696b452bf8099f0858`:
/// - `onnx/model_quantized.onnx` — 569,694,530 bytes, LFS oid
///   `0826f8c1ab9edf1801db86c61919d4d108e8bfc0b809ec823ad366882ff0b77d`
/// - `tokenizer.json` — 17,082,821 bytes, LFS oid
///   `6710678b12670bc442b99edc952c4d996ae309a7020c1fa0096dd245c2faf790`
///
/// Note: an earlier reference hash `f3d37b38…53eb` was **wrong** for this
/// file. The API reports that hash for `onnx/sentence_transformers_quantized.onnx`
/// (which must not be used); `onnx/model_quantized.onnx` at the pinned revision
/// has the hash above. The model is a single file without `.onnx_data`.
pub fn bge_m3_spec() -> ModelSpec {
    ModelSpec {
        id: NATIVE_MODEL_ID.to_string(),
        repo: BGE_M3_REPO.to_string(),
        revision: BGE_M3_REVISION.to_string(),
        quantization: NATIVE_MODEL_QUANTIZATION.to_string(),
        files: vec![
            ModelFileSpec {
                path: "onnx/model_quantized.onnx".to_string(),
                size: 569_694_530,
                sha256: "0826f8c1ab9edf1801db86c61919d4d108e8bfc0b809ec823ad366882ff0b77d"
                    .to_string(),
            },
            ModelFileSpec {
                path: "tokenizer.json".to_string(),
                size: 17_082_821,
                sha256: "6710678b12670bc442b99edc952c4d996ae309a7020c1fa0096dd245c2faf790"
                    .to_string(),
            },
        ],
        dim: NATIVE_MODEL_DIMENSION,
    }
}

/// `dirs::data_dir()/<app>/models`. `CITESEEK_MODELS_DIR` overrides it for
/// tests and portable installs.
pub fn models_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("CITESEEK_MODELS_DIR")
        && !raw.trim().is_empty()
    {
        return PathBuf::from(raw.trim());
    }
    dirs::data_dir()
        .map(|dir| dir.join("CiteSeek").join("models"))
        .unwrap_or_else(|| PathBuf::from("models"))
}

/// Hugging Face endpoint, overridable with `CITESEEK_HF_ENDPOINT`.
pub fn default_hf_endpoint() -> String {
    std::env::var("CITESEEK_HF_ENDPOINT")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_HF_ENDPOINT.to_string())
}

/// Whether this build can run the native embedding backend: the
/// `native-embedding` feature is on and the target has a prebuilt ONNX Runtime
/// archive (Windows x64, Linux x64, Apple Silicon macOS).
pub fn platform_supported() -> bool {
    crate::native_embedding::platform_supported()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelManifest {
    pub model_id: String,
    pub repo: String,
    pub revision: String,
    pub quantization: String,
    pub dimension: usize,
    pub files: Vec<ModelFileSpec>,
    pub downloaded_at_unix: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    /// Files are not on disk or are not verified yet.
    NotDownloaded,
    /// Model is present and verified but the native provider is not active.
    Inactive,
    /// Model is present, verified, and the native provider is active.
    Active,
    /// The current platform has no native embedding backend.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Idle,
    Fetching,
    Downloading,
    Verifying,
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub state: DownloadState,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    /// 0-100, or `None` while the total size is unknown.
    pub percent: Option<f64>,
    pub downloaded_mb: f64,
    pub total_mb: Option<f64>,
    pub message: Option<String>,
    pub error: Option<String>,
}

impl Default for DownloadProgress {
    fn default() -> Self {
        Self {
            state: DownloadState::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            percent: None,
            downloaded_mb: 0.0,
            total_mb: None,
            message: None,
            error: None,
        }
    }
}

impl DownloadProgress {
    fn with_values(
        state: DownloadState,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        message: Option<String>,
        error: Option<String>,
    ) -> Self {
        let percent = total_bytes
            .filter(|total| *total > 0)
            .map(|total| (downloaded_bytes as f64 * 100.0 / total as f64).clamp(0.0, 100.0));
        Self {
            state,
            downloaded_bytes,
            total_bytes,
            percent,
            downloaded_mb: downloaded_bytes as f64 / (1024.0 * 1024.0),
            total_mb: total_bytes.map(|total| total as f64 / (1024.0 * 1024.0)),
            message,
            error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OllamaStatus {
    pub running: bool,
    pub url: String,
    pub has_bge_m3: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    /// `not_downloaded` | `inactive` | `active` | `unavailable`
    pub state: ModelState,
    pub model_id: String,
    pub model_present: bool,
    pub active: bool,
    pub platform_supported: bool,
    pub provider: ProviderKind,
    /// Path of the model file when present.
    pub file_path: String,
    pub size_bytes: Option<u64>,
    pub checksum: Option<String>,
    pub manifest_valid: bool,
    pub download: DownloadProgress,
    pub index: IndexStatus,
    pub ollama: OllamaStatus,
}

#[derive(Debug)]
enum AttemptError {
    Cancelled,
    Fatal(String),
}

/// State machine used by [`ModelManager::status`]. Kept separate so the
/// unavailable/platform case can be tested on every platform.
pub fn classify_state(
    platform_supported: bool,
    manifest_valid: bool,
    provider: ProviderKind,
) -> ModelState {
    if !platform_supported {
        return ModelState::Unavailable;
    }
    if !manifest_valid {
        return ModelState::NotDownloaded;
    }
    if provider == ProviderKind::Native {
        ModelState::Active
    } else {
        ModelState::Inactive
    }
}

#[derive(Clone)]
pub struct ModelManager {
    root: Arc<PathBuf>,
    hf_endpoint: Arc<String>,
    spec: Arc<ModelSpec>,
    http: reqwest::Client,
    progress_tx: Arc<watch::Sender<DownloadProgress>>,
    cancel: Arc<Mutex<CancellationToken>>,
    running: Arc<AtomicBool>,
    task: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl ModelManager {
    pub fn new(root: PathBuf, hf_endpoint: impl Into<String>, spec: ModelSpec) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            // Hugging Face serves files through a redirect to its CDN; the
            // Range header must survive that redirect for resume to work.
            .redirect(reqwest::redirect::Policy::limited(10))
            .user_agent(crate::source_http::USER_AGENT)
            .build()
            .expect("HTTP client untuk unduhan model harus dapat dibuat");
        let (progress_tx, _) = watch::channel(DownloadProgress::default());
        Self {
            root: Arc::new(root),
            hf_endpoint: Arc::new(hf_endpoint.into().trim_end_matches('/').to_string()),
            spec: Arc::new(spec),
            http,
            progress_tx: Arc::new(progress_tx),
            cancel: Arc::new(Mutex::new(CancellationToken::new())),
            running: Arc::new(AtomicBool::new(false)),
            task: Arc::new(Mutex::new(None)),
        }
    }

    pub fn spec(&self) -> &ModelSpec {
        &self.spec
    }

    pub fn model_dir(&self) -> PathBuf {
        self.root.join(&self.spec.id)
    }

    pub fn model_file_path(&self) -> PathBuf {
        let first = self
            .spec
            .files
            .first()
            .map(|file| file.path.as_str())
            .unwrap_or(NATIVE_MODEL_ID);
        self.file_path(first)
    }

    fn file_path(&self, relative: &str) -> PathBuf {
        self.model_dir().join(relative)
    }

    fn part_path(&self, relative: &str) -> PathBuf {
        let mut name = self.file_path(relative).into_os_string();
        name.push(".part");
        PathBuf::from(name)
    }

    fn manifest_path(&self) -> PathBuf {
        self.model_dir().join(MANIFEST_FILE)
    }

    fn download_url(&self, file: &ModelFileSpec) -> String {
        format!(
            "{}/{}/resolve/{}/{}",
            self.hf_endpoint.as_str(),
            self.spec.repo,
            self.spec.revision,
            file.path
        )
    }

    pub fn progress(&self) -> DownloadProgress {
        self.progress_tx.borrow().clone()
    }

    /// Subscribe to progress updates (for SSE or a UI watcher).
    pub fn subscribe(&self) -> watch::Receiver<DownloadProgress> {
        self.progress_tx.subscribe()
    }

    fn set_progress(&self, progress: DownloadProgress) {
        self.progress_tx.send_replace(progress);
    }

    fn update_progress(
        &self,
        state: DownloadState,
        downloaded: u64,
        total: Option<u64>,
        message: Option<String>,
        error: Option<String>,
    ) {
        self.set_progress(DownloadProgress::with_values(
            state, downloaded, total, message, error,
        ));
    }

    async fn read_manifest(&self) -> Option<ModelManifest> {
        let bytes = tokio::fs::read(self.manifest_path()).await.ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Manifest must describe this exact spec, and every pinned file must
    /// exist with the expected size. The model is only ready when *all* files
    /// (model and tokenizer) are present.
    async fn valid_manifest(&self) -> Option<ModelManifest> {
        let manifest = self.read_manifest().await?;
        if manifest.model_id != self.spec.id
            || manifest.repo != self.spec.repo
            || manifest.revision != self.spec.revision
            || manifest.quantization != self.spec.quantization
            || manifest.dimension != self.spec.dim
            || manifest.files != self.spec.files
        {
            return None;
        }
        for file in &self.spec.files {
            let metadata = tokio::fs::metadata(self.file_path(&file.path)).await.ok()?;
            if metadata.len() != file.size {
                return None;
            }
        }
        Some(manifest)
    }

    async fn all_files_present(&self) -> bool {
        for file in &self.spec.files {
            let metadata = match tokio::fs::metadata(self.file_path(&file.path)).await {
                Ok(metadata) => metadata,
                Err(_) => return false,
            };
            if metadata.len() != file.size {
                return false;
            }
        }
        true
    }

    /// Whether the model is fully downloaded and verified.
    pub async fn is_ready(&self) -> bool {
        self.valid_manifest().await.is_some()
    }

    /// Start downloading every missing/invalid file in the background. Returns
    /// immediately. Only one download may run at a time.
    pub fn start_download(&self) -> Result<(), AppError> {
        if !platform_supported() {
            return Err(AppError::BadRequest(
                "model embedding native tidak tersedia di platform ini".to_string(),
            ));
        }
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::BadRequest(
                "unduhan model sedang berjalan".to_string(),
            ));
        }
        let token = CancellationToken::new();
        *self.cancel.lock().expect("mutex cancel") = token.clone();
        let total: u64 = self.spec.files.iter().map(|file| file.size).sum();
        self.update_progress(
            DownloadState::Fetching,
            0,
            Some(total),
            Some("menyiapkan unduhan model".to_string()),
            None,
        );
        let manager = self.clone();
        let handle = tokio::spawn(async move {
            let outcome = manager.download_all(&token).await;
            match outcome {
                Ok(()) => {
                    let total: u64 = manager.spec.files.iter().map(|file| file.size).sum();
                    manager.update_progress(
                        DownloadState::Done,
                        total,
                        Some(total),
                        Some("model siap digunakan".to_string()),
                        None,
                    );
                }
                Err(AttemptError::Cancelled) => {
                    let current = manager.progress();
                    manager.update_progress(
                        DownloadState::Cancelled,
                        current.downloaded_bytes,
                        current.total_bytes,
                        Some("unduhan dibatalkan; file .part disimpan untuk dilanjutkan"
                            .to_string()),
                        None,
                    );
                }
                Err(AttemptError::Fatal(message)) => {
                    let current = manager.progress();
                    manager.update_progress(
                        DownloadState::Failed,
                        current.downloaded_bytes,
                        current.total_bytes,
                        None,
                        Some(message),
                    );
                }
            }
            manager.running.store(false, Ordering::SeqCst);
        });
        *self.task.lock().expect("mutex task") = Some(handle);
        Ok(())
    }

    /// Request cancellation. The `.part` file is kept so the next
    /// [`Self::start_download`] resumes with an HTTP Range request.
    pub fn cancel_download(&self) -> bool {
        if !self.running.load(Ordering::SeqCst) {
            return false;
        }
        self.cancel.lock().expect("mutex cancel").cancel();
        true
    }

    async fn pause_or_cancel(
        token: &CancellationToken,
        duration: Duration,
    ) -> Result<(), AttemptError> {
        tokio::select! {
            _ = token.cancelled() => Err(AttemptError::Cancelled),
            _ = tokio::time::sleep(duration) => Ok(()),
        }
    }

    async fn download_all(&self, token: &CancellationToken) -> Result<(), AttemptError> {
        if token.is_cancelled() {
            return Err(AttemptError::Cancelled);
        }
        let spec = self.spec.clone();
        let total: u64 = spec.files.iter().map(|file| file.size).sum();
        let dir = self.model_dir();
        tokio::fs::create_dir_all(&dir).await.map_err(io_failure)?;

        let mut completed = 0u64;
        for file in &spec.files {
            if token.is_cancelled() {
                return Err(AttemptError::Cancelled);
            }
            self.download_one(&spec, file, completed, total, token)
                .await?;
            completed += file.size;
            if let Some(parent) = self.file_path(&file.path).parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            self.update_progress(
                DownloadState::Downloading,
                completed.min(total),
                Some(total),
                Some(format!("selesai: {}", file.path)),
                None,
            );
        }
        self.write_manifest()
            .await
            .map_err(|err| AttemptError::Fatal(err.to_string()))?;
        Ok(())
    }

    async fn download_one(
        &self,
        _spec: &ModelSpec,
        file: &ModelFileSpec,
        completed_before: u64,
        total: u64,
        token: &CancellationToken,
    ) -> Result<(), AttemptError> {
        let final_path = self.file_path(&file.path);
        let part_path = self.part_path(&file.path);
        if let Some(parent) = final_path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(io_failure)?;
        }

        // A previous run may already have produced the final file.
        if final_path.is_file() {
            let same_size = tokio::fs::metadata(&final_path)
                .await
                .map(|metadata| metadata.len() == file.size)
                .unwrap_or(false);
            if same_size && sha256_file(&final_path).await.ok().as_deref() == Some(file.sha256.as_str()) {
                return Ok(());
            }
            let _ = tokio::fs::remove_file(&final_path).await;
        }

        let mut have = tokio::fs::metadata(&part_path)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if have > file.size {
            let _ = tokio::fs::remove_file(&part_path).await;
            have = 0;
        }
        // Seed the streaming hasher with the bytes already on disk so the
        // resumed download still ends with one continuous SHA-256.
        let mut hasher = if have > 0 {
            Some(
                sha256_state(&part_path)
                    .await
                    .map_err(|err| AttemptError::Fatal(err.to_string()))?,
            )
        } else {
            Some(Sha256::new())
        };
        self.update_progress(
            DownloadState::Downloading,
            completed_before + have,
            Some(total),
            Some(format!("mengunduh {}", file.path)),
            None,
        );

        let mut attempts = 0usize;
        loop {
            if token.is_cancelled() {
                return Err(AttemptError::Cancelled);
            }
            if have >= file.size {
                break;
            }
            attempts += 1;
            let mut request = self.http.get(self.download_url(file));
            if have > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let response = tokio::select! {
                _ = token.cancelled() => return Err(AttemptError::Cancelled),
                result = request.send() => result,
            };
            let response = match response {
                Ok(response) => response,
                Err(err) => {
                    if attempts >= MAX_DOWNLOAD_ATTEMPTS {
                        return Err(AttemptError::Fatal(format!(
                            "gagal terhubung ke Hugging Face setelah {attempts} percobaan: {err}"
                        )));
                    }
                    Self::pause_or_cancel(token, Duration::from_secs(1)).await?;
                    continue;
                }
            };
            let status = response.status();
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                if have == file.size {
                    break;
                }
                let _ = tokio::fs::remove_file(&part_path).await;
                have = 0;
                hasher = Some(Sha256::new());
                continue;
            }
            if !status.is_success() {
                if status.is_server_error() && attempts < MAX_DOWNLOAD_ATTEMPTS {
                    Self::pause_or_cancel(token, Duration::from_secs(1)).await?;
                    continue;
                }
                return Err(AttemptError::Fatal(format!(
                    "server unduhan mengembalikan HTTP {status}"
                )));
            }
            let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
            if have > 0 && !resumed {
                // The server ignored the Range header: start over.
                have = 0;
                hasher = Some(Sha256::new());
            }
            let mut options = tokio::fs::OpenOptions::new();
            options.create(true).write(true);
            if have > 0 {
                options.append(true);
            } else {
                options.truncate(true);
            }
            let mut disk = options.open(&part_path).await.map_err(io_failure)?;
            let mut stream = response.bytes_stream();
            let mut stream_error: Option<String> = None;
            loop {
                let next = tokio::select! {
                    _ = token.cancelled() => {
                        let _ = disk.flush().await;
                        return Err(AttemptError::Cancelled);
                    }
                    next = stream.next() => next,
                };
                let Some(item) = next else {
                    break;
                };
                let chunk = match item {
                    Ok(chunk) => chunk,
                    Err(err) => {
                        stream_error = Some(err.to_string());
                        break;
                    }
                };
                if have + chunk.len() as u64 > file.size {
                    return Err(AttemptError::Fatal(format!(
                        "ukuran unduhan melebihi ukuran resmi ({} byte)",
                        file.size
                    )));
                }
                disk.write_all(&chunk).await.map_err(io_failure)?;
                if let Some(active) = hasher.as_mut() {
                    active.update(&chunk);
                }
                have += chunk.len() as u64;
                self.update_progress(
                    DownloadState::Downloading,
                    completed_before + have,
                    Some(total),
                    Some(format!("mengunduh {}", file.path)),
                    None,
                );
            }
            let _ = disk.flush().await;
            drop(disk);
            if let Some(error) = stream_error {
                if attempts >= MAX_DOWNLOAD_ATTEMPTS {
                    return Err(AttemptError::Fatal(format!(
                        "koneksi terputus saat mengunduh {}: {error}",
                        file.path
                    )));
                }
                Self::pause_or_cancel(token, Duration::from_secs(1)).await?;
                continue;
            }
            if have >= file.size {
                break;
            }
            if attempts >= MAX_DOWNLOAD_ATTEMPTS {
                return Err(AttemptError::Fatal(format!(
                    "unduhan {} berhenti prematur pada {have} dari {} byte",
                    file.path, file.size
                )));
            }
            Self::pause_or_cancel(token, Duration::from_secs(1)).await?;
        }

        if token.is_cancelled() {
            return Err(AttemptError::Cancelled);
        }
        let part_len = tokio::fs::metadata(&part_path)
            .await
            .map_err(io_failure)?
            .len();
        if part_len != file.size {
            return Err(AttemptError::Fatal(format!(
                "ukuran {} tidak cocok: {part_len} byte, seharusnya {} byte",
                file.path, file.size
            )));
        }
        self.update_progress(
            DownloadState::Verifying,
            completed_before + file.size,
            Some(total),
            Some(format!("memverifikasi SHA-256 {}", file.path)),
            None,
        );
        let actual = hex(&hasher
            .take()
            .expect("hasher harus tersedia")
            .finalize());
        if token.is_cancelled() {
            return Err(AttemptError::Cancelled);
        }
        if !actual.eq_ignore_ascii_case(&file.sha256) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AttemptError::Fatal(format!(
                "checksum {} tidak cocok (diharapkan {}, didapat {actual}); unduhan dihapus",
                file.path, file.sha256
            )));
        }
        if final_path.exists() {
            let _ = tokio::fs::remove_file(&final_path).await;
        }
        tokio::fs::rename(&part_path, &final_path)
            .await
            .map_err(|err| AttemptError::Fatal(format!("gagal memindahkan {}: {err}", file.path)))?;
        Ok(())
    }

    async fn write_manifest(&self) -> Result<(), AppError> {
        let manifest = ModelManifest {
            model_id: self.spec.id.clone(),
            repo: self.spec.repo.clone(),
            revision: self.spec.revision.clone(),
            quantization: self.spec.quantization.clone(),
            dimension: self.spec.dim,
            files: self.spec.files.clone(),
            downloaded_at_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
        };
        let manifest_json = serde_json::to_vec_pretty(&manifest)?;
        let temp_manifest = self.manifest_path().with_extension("json.tmp");
        tokio::fs::write(&temp_manifest, manifest_json).await?;
        if self.manifest_path().exists() {
            let _ = tokio::fs::remove_file(self.manifest_path()).await;
        }
        tokio::fs::rename(&temp_manifest, self.manifest_path()).await?;
        Ok(())
    }

    /// Detect a running Ollama and whether it has an embedding model named
    /// `bge-m3`.
    pub async fn detect_ollama(&self, url: &str) -> OllamaStatus {
        let base = url.trim_end_matches('/').to_string();
        let endpoint = format!("{base}/api/tags");
        let mut status = OllamaStatus {
            url: base,
            ..Default::default()
        };
        let response = match self
            .http
            .get(&endpoint)
            .timeout(Duration::from_millis(1500))
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                status.error = Some(err.to_string());
                return status;
            }
        };
        if !response.status().is_success() {
            status.error = Some(format!("HTTP {}", response.status()));
            return status;
        }
        let parsed = match response.json::<OllamaTags>().await {
            Ok(parsed) => parsed,
            Err(err) => {
                status.error = Some(err.to_string());
                return status;
            }
        };
        status.running = true;
        for model in parsed.models {
            let names: Vec<&str> = model
                .name
                .iter()
                .chain(model.model.iter())
                .map(String::as_str)
                .collect();
            if names.is_empty() {
                continue;
            }
            if names.iter().any(|name| is_bge_m3_model(name)) {
                status.has_bge_m3 = true;
            }
            if let Some(name) = model.name.or(model.model) {
                status.models.push(name);
            }
        }
        status
    }

    /// Current model state: not downloaded, present but inactive, active, or
    /// unavailable on this platform.
    pub async fn status(
        &self,
        pool: &SqlitePool,
        fallback_provider: ProviderKind,
        ollama_url: &str,
    ) -> Result<ModelStatus, AppError> {
        let provider = selected_provider(pool, fallback_provider).await;
        let manifest = self.valid_manifest().await;
        let manifest_valid = manifest.is_some();
        let supported = platform_supported();
        let state = classify_state(supported, manifest_valid, provider);
        let file_path = self.model_file_path();
        let model_present = self.all_files_present().await;
        let size_bytes = tokio::fs::metadata(&file_path)
            .await
            .ok()
            .map(|metadata| metadata.len());
        let checksum = manifest
            .as_ref()
            .and_then(|manifest| manifest.files.first())
            .map(|file| file.sha256.clone());
        Ok(ModelStatus {
            state,
            model_id: self.spec.id.clone(),
            model_present,
            active: state == ModelState::Active,
            platform_supported: supported,
            provider,
            file_path: file_path.to_string_lossy().to_string(),
            size_bytes,
            checksum,
            manifest_valid,
            download: self.progress(),
            index: index_meta::load(pool).await?,
            ollama: self.detect_ollama(ollama_url).await,
        })
    }

    /// Make the native provider active. All model files must already be
    /// downloaded and verified.
    pub async fn activate(&self, pool: &SqlitePool) -> Result<(), AppError> {
        if !platform_supported() {
            return Err(AppError::BadRequest(
                "model embedding native tidak tersedia di platform ini".to_string(),
            ));
        }
        if !self.is_ready().await {
            return Err(AppError::BadRequest(
                "model native belum diunduh atau verifikasi gagal; unduh model terlebih dahulu"
                    .to_string(),
            ));
        }
        set_provider(pool, ProviderKind::Native).await
    }

    /// Cancel any running download and delete all model files, `.part` files,
    /// and the manifest. If the native provider was active, provider selection
    /// falls back to `api`.
    pub async fn delete(&self, pool: &SqlitePool) -> Result<(), AppError> {
        self.cancel.lock().expect("mutex cancel").cancel();
        let handle = self.task.lock().expect("mutex task").take();
        if let Some(handle) = handle {
            handle.abort();
            let _ = handle.await;
        }
        self.running.store(false, Ordering::SeqCst);
        for file in &self.spec.files {
            for path in [self.file_path(&file.path), self.part_path(&file.path)] {
                remove_if_exists(&path).await?;
            }
        }
        remove_if_exists(&self.manifest_path()).await?;
        let _ = tokio::fs::remove_dir(self.model_dir()).await;
        if selected_provider(pool, ProviderKind::Api).await == ProviderKind::Native {
            set_provider(pool, ProviderKind::Api).await?;
        }
        self.set_progress(DownloadProgress::default());
        Ok(())
    }
}

impl Default for ModelManager {
    fn default() -> Self {
        Self::new(models_dir(), default_hf_endpoint(), bge_m3_spec())
    }
}

async fn remove_if_exists(path: &Path) -> Result<(), AppError> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::Io(err)),
    }
}

#[derive(Deserialize)]
struct OllamaTags {
    #[serde(default)]
    models: Vec<OllamaModel>,
}

#[derive(Deserialize)]
struct OllamaModel {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    capabilities: Vec<String>,
}

fn is_bge_m3_model(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    base == "bge-m3" || base.starts_with("bge-m3:") || base.starts_with("bge-m3-")
}

fn io_failure(err: std::io::Error) -> AttemptError {
    let disk_full = err.kind() == std::io::ErrorKind::StorageFull
        || matches!(err.raw_os_error(), Some(28) | Some(112));
    if disk_full {
        AttemptError::Fatal(format!(
            "ruang disk tidak cukup untuk menyimpan model: {err}"
        ))
    } else {
        AttemptError::Fatal(format!("gagal menulis model ke disk: {err}"))
    }
}

async fn sha256_state(path: &Path) -> Result<Sha256, AppError> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<Sha256, AppError> {
        use std::io::Read;
        let mut file = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1024 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hasher)
    })
    .await
    .map_err(|err| AppError::Internal(format!("task verifikasi checksum gagal: {err}")))?
}

async fn sha256_file(path: &Path) -> Result<String, AppError> {
    let hasher = sha256_state(path).await?;
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

/// Provider stored in `app_settings`, falling back to configuration.
pub async fn selected_provider(pool: &SqlitePool, fallback: ProviderKind) -> ProviderKind {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(PROVIDER_SETTING_KEY)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    value
        .as_deref()
        .and_then(ProviderKind::parse)
        .unwrap_or(fallback)
}

/// Persist the provider choice. Selecting `native` requires all model files to
/// be downloaded and verified; see [`ModelManager::activate`].
pub async fn set_provider(pool: &SqlitePool, kind: ProviderKind) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(PROVIDER_SETTING_KEY)
    .bind(kind.as_str())
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP API (the UI is built separately and consumes these endpoints)
// ---------------------------------------------------------------------------

async fn status_handler(State(state): State<AppState>) -> Result<Json<ModelStatus>, AppError> {
    let status = state
        .models
        .status(&state.db, state.config.embed_provider, &state.config.ollama_url)
        .await?;
    Ok(Json(status))
}

async fn provider_handler(State(state): State<AppState>) -> Json<serde_json::Value> {
    let provider = selected_provider(&state.db, state.config.embed_provider).await;
    Json(serde_json::json!({
        "provider": provider,
        "available": ProviderKind::ALL,
        "platform_supported": platform_supported(),
    }))
}

#[derive(Deserialize)]
struct ProviderInput {
    provider: String,
}

async fn sync_index_switch(state: &AppState, kind: ProviderKind) -> Result<(), AppError> {
    let model = state
        .embed
        .resolve_model()
        .await
        .unwrap_or_else(|_| state.embed.model().to_string());
    let target = crate::embeddings::index_identity(kind, &model);
    index_meta::check_provider_switch(&state.db, &target).await?;
    Ok(())
}

async fn set_provider_handler(
    State(state): State<AppState>,
    Json(input): Json<ProviderInput>,
) -> Result<Json<serde_json::Value>, AppError> {
    let kind = ProviderKind::parse(&input.provider).ok_or_else(|| {
        AppError::BadRequest("provider harus 'native', 'ollama', atau 'api'".to_string())
    })?;
    if kind == ProviderKind::Native && !state.models.is_ready().await {
        return Err(AppError::BadRequest(
            "model native belum diunduh; unduh model lalu aktifkan terlebih dahulu".to_string(),
        ));
    }
    set_provider(&state.db, kind).await?;
    sync_index_switch(&state, kind).await?;
    Ok(Json(serde_json::json!({ "provider": kind })))
}

async fn start_download_handler(
    State(state): State<AppState>,
) -> Result<Json<DownloadProgress>, AppError> {
    state.models.start_download()?;
    Ok(Json(state.models.progress()))
}

async fn cancel_download_handler(State(state): State<AppState>) -> Json<serde_json::Value> {
    let cancelled = state.models.cancel_download();
    Json(serde_json::json!({ "cancelled": cancelled }))
}

async fn activate_handler(State(state): State<AppState>) -> Result<Json<ModelStatus>, AppError> {
    state.models.activate(&state.db).await?;
    sync_index_switch(&state, ProviderKind::Native).await?;
    Ok(Json(
        state
            .models
            .status(&state.db, state.config.embed_provider, &state.config.ollama_url)
            .await?,
    ))
}

async fn delete_handler(State(state): State<AppState>) -> Result<Json<ModelStatus>, AppError> {
    let was_native = selected_provider(&state.db, state.config.embed_provider).await == ProviderKind::Native;
    state.models.delete(&state.db).await?;
    if was_native {
        let fallback = selected_provider(&state.db, state.config.embed_provider).await;
        sync_index_switch(&state, fallback).await?;
    }
    Ok(Json(
        state
            .models
            .status(&state.db, state.config.embed_provider, &state.config.ollama_url)
            .await?,
    ))
}

async fn rebuild_index_handler(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT c.id, COALESCE(NULLIF(p.file_hash, ''), 'paper:' || p.id) AS file_hash, c.text \
         FROM chunks c JOIN papers p ON p.id = c.paper_id ORDER BY c.id",
    )
    .fetch_all(&state.db)
    .await?;

    sqlx::query("DELETE FROM embeddings")
        .execute(&state.db)
        .await?;
    index_meta::reset(&state.db).await?;

    let mut rebuilt_chunks: usize = 0;
    for batch in rows.chunks(32) {
        let texts: Vec<String> = batch.iter().map(|(_, _, text)| text.clone()).collect();
        let output = state.embed.embed_passages_with_model(&texts).await?;
        if output.vectors.len() != batch.len() {
            return Err(AppError::InvalidResponse(format!(
                "jumlah vektor {} tidak cocok dengan jumlah chunk {}",
                output.vectors.len(),
                batch.len()
            )));
        }
        let mut tx = state.db.begin().await?;
        for ((chunk_id, file_hash, _), vector) in batch.iter().zip(output.vectors.iter()) {
            let encoded = crate::vector::encode_vector(vector);
            sqlx::query(
                "INSERT INTO embeddings (file_hash, model, chunk_id, vector) VALUES (?, ?, ?, ?)",
            )
            .bind(file_hash)
            .bind(&output.model)
            .bind(chunk_id)
            .bind(encoded)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        rebuilt_chunks += batch.len();
    }

    let status = state
        .models
        .status(&state.db, state.config.embed_provider, &state.config.ollama_url)
        .await?;
    Ok(Json(serde_json::json!({
        "rebuilt_chunks": rebuilt_chunks,
        "status": status,
    })))
}

async fn detect_ollama_handler(State(state): State<AppState>) -> Json<OllamaStatus> {
    Json(state.models.detect_ollama(&state.config.ollama_url).await)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/embedding/status", get(status_handler))
        .route(
            "/api/embedding/provider",
            get(provider_handler).put(set_provider_handler),
        )
        .route("/api/embedding/model/download", post(start_download_handler))
        .route("/api/embedding/model/cancel", post(cancel_download_handler))
        .route("/api/embedding/model/activate", post(activate_handler))
        .route("/api/embedding/model", axum::routing::delete(delete_handler))
        .route("/api/embedding/ollama/detect", post(detect_ollama_handler))
        .route("/api/embedding/index/rebuild", post(rebuild_index_handler))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex as StdMutex;

    use axum::body::Body;
    use axum::extract::State as AxumState;
    use axum::http::{HeaderMap, StatusCode, Uri, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use axum::Router;
    use serde_json::json;

    const MODEL_BYTES: &[u8] = b"citeseek-onnx-model-bytes-0123456789";
    const TOKENIZER_BYTES: &[u8] = b"{\"version\":\"1.0\"}";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    #[derive(Clone)]
    struct TestServer {
        files: Arc<HashMap<String, Vec<u8>>>,
        delay: Duration,
        support_range: bool,
        ignore_range_paths: Arc<HashSet<String>>,
        redirects: Arc<HashMap<String, String>>,
        requests: Arc<StdMutex<Vec<(String, Option<String>)>>>,
    }

    impl TestServer {
        fn ranges_for(&self, path: &str) -> Vec<Option<String>> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(requested, _)| requested == path)
                .map(|(_, range)| range.clone())
                .collect()
        }
    }

    async fn serve_file(
        AxumState(state): AxumState<TestServer>,
        headers: HeaderMap,
        uri: Uri,
    ) -> Response {
        let path = uri.path().trim_start_matches('/').to_string();
        let range = headers
            .get(header::RANGE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        state
            .requests
            .lock()
            .unwrap()
            .push((path.clone(), range.clone()));
        if let Some(target) = state.redirects.get(&path) {
            return axum::response::Redirect::temporary(target).into_response();
        }
        let Some(bytes) = state.files.get(&path).cloned() else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !state.delay.is_zero() {
            tokio::time::sleep(state.delay).await;
        }
        let len = bytes.len() as u64;
        let serve_range = state.support_range && !state.ignore_range_paths.contains(&path);
        if serve_range && let Some(spec) = range.as_deref().and_then(|value| value.strip_prefix("bytes=")) {
            if let Some((start, _)) = spec.split_once('-')
                && let Ok(start) = start.parse::<u64>()
            {
                if start >= len {
                    return Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                        .body(Body::empty())
                        .unwrap();
                }
                let body = bytes[start as usize..].to_vec();
                return Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{}/{}", len - 1, len),
                    )
                    .header(header::CONTENT_LENGTH, body.len())
                    .body(Body::from(body))
                    .unwrap();
            }
        }
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, len)
            .body(Body::from(bytes))
            .unwrap()
    }

    struct TestServerHandle {
        url: String,
        state: TestServer,
        task: JoinHandle<()>,
    }

    impl Drop for TestServerHandle {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn start_server(
        files: Vec<(&str, Vec<u8>)>,
        delay: Duration,
        support_range: bool,
    ) -> TestServerHandle {
        let map: HashMap<String, Vec<u8>> = files
            .into_iter()
            .map(|(path, bytes)| (path.to_string(), bytes))
            .collect();
        let state = TestServer {
            files: Arc::new(map),
            delay,
            support_range,
            ignore_range_paths: Arc::new(HashSet::new()),
            redirects: Arc::new(HashMap::new()),
            requests: Arc::new(StdMutex::new(Vec::new())),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/{*path}", get(serve_file))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        TestServerHandle {
            url: format!("http://{addr}"),
            state,
            task,
        }
    }

    fn model_path(spec: &ModelSpec, file: &ModelFileSpec) -> String {
        format!("{}/resolve/{}/{}", spec.repo, spec.revision, file.path)
    }

    fn test_spec() -> ModelSpec {
        ModelSpec {
            id: "bge-m3".to_string(),
            repo: "test/repo".to_string(),
            revision: "rev123".to_string(),
            quantization: "int8".to_string(),
            files: vec![
                ModelFileSpec {
                    path: "onnx/model_quantized.onnx".to_string(),
                    size: MODEL_BYTES.len() as u64,
                    sha256: sha256_hex(MODEL_BYTES),
                },
                ModelFileSpec {
                    path: "tokenizer.json".to_string(),
                    size: TOKENIZER_BYTES.len() as u64,
                    sha256: sha256_hex(TOKENIZER_BYTES),
                },
            ],
            dim: 2,
        }
    }

    fn server_files(spec: &ModelSpec) -> Vec<(&'static str, Vec<u8>)> {
        // Leak the request paths so the helper can use &str keys; tests are
        // short-lived processes so this is harmless.
        let model: &'static str =
            Box::leak(model_path(spec, &spec.files[0]).into_boxed_str());
        let tokenizer: &'static str =
            Box::leak(model_path(spec, &spec.files[1]).into_boxed_str());
        vec![(model, MODEL_BYTES.to_vec()), (tokenizer, TOKENIZER_BYTES.to_vec())]
    }

    async fn wait_for_state(manager: &ModelManager, wanted: &[DownloadState]) {
        for _ in 0..500 {
            let state = manager.progress().state;
            if wanted.contains(&state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "state unduhan tidak mencapai {:?}: {:?}",
            wanted,
            manager.progress()
        );
    }

    #[test]
    fn pinned_spec_matches_verified_reference() {
        let spec = bge_m3_spec();
        assert_eq!(spec.repo, "Xenova/bge-m3");
        assert_eq!(spec.revision, "4de13258303883538bd53b696b452bf8099f0858");
        assert_eq!(spec.dim, 1024);
        assert_eq!(spec.files.len(), 2);
        assert_eq!(spec.files[0].path, "onnx/model_quantized.onnx");
        assert_eq!(spec.files[0].size, 569_694_530);
        assert_eq!(
            spec.files[0].sha256,
            "0826f8c1ab9edf1801db86c61919d4d108e8bfc0b809ec823ad366882ff0b77d"
        );
        assert_eq!(spec.files[1].path, "tokenizer.json");
        assert_eq!(spec.files[1].size, 17_082_821);
        assert_eq!(
            spec.files[1].sha256,
            "6710678b12670bc442b99edc952c4d996ae309a7020c1fa0096dd245c2faf790"
        );
        // The forbidden sentence_transformers variant and the old reference
        // hash must not be part of the spec.
        assert!(spec.files.iter().all(|file| !file.path.contains("sentence_transformers")));
        assert!(
            spec.files
                .iter()
                .all(|file| file.sha256 != "f3d37b38cb8d799cd3ff931dcb93282d7a1eedff216a6e88eb0ee95bab5533eb")
        );
    }

    #[tokio::test]
    async fn download_full_verifies_both_files_and_renames_parts() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::ZERO, true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec.clone());
        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Done, DownloadState::Failed]).await;
        let progress = manager.progress();
        assert_eq!(progress.state, DownloadState::Done, "{progress:?}");
        assert_eq!(
            progress.downloaded_bytes,
            (MODEL_BYTES.len() + TOKENIZER_BYTES.len()) as u64
        );
        assert_eq!(progress.percent, Some(100.0));
        assert_eq!(
            tokio::fs::read(manager.file_path("onnx/model_quantized.onnx"))
                .await
                .unwrap(),
            MODEL_BYTES
        );
        assert_eq!(
            tokio::fs::read(manager.file_path("tokenizer.json"))
                .await
                .unwrap(),
            TOKENIZER_BYTES
        );
        assert!(!manager.part_path("onnx/model_quantized.onnx").exists());
        assert!(!manager.part_path("tokenizer.json").exists());
        let manifest = manager.read_manifest().await.unwrap();
        assert_eq!(manifest.revision, spec.revision);
        assert_eq!(manifest.files, spec.files);
        assert!(manager.is_ready().await);
    }

    #[tokio::test]
    async fn resume_from_part_sends_range_and_keeps_checksum_valid() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::ZERO, true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec.clone());
        let split = 10usize;
        tokio::fs::create_dir_all(manager.model_dir().join("onnx"))
            .await
            .unwrap();
        tokio::fs::write(
            manager.part_path("onnx/model_quantized.onnx"),
            &MODEL_BYTES[..split],
        )
        .await
        .unwrap();

        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Done, DownloadState::Failed]).await;
        assert_eq!(manager.progress().state, DownloadState::Done, "{:?}", manager.progress());
        assert_eq!(
            tokio::fs::read(manager.file_path("onnx/model_quantized.onnx"))
                .await
                .unwrap(),
            MODEL_BYTES
        );
        let model_request = model_path(&spec, &spec.files[0]);
        let ranges = server.state.ranges_for(&model_request);
        assert!(
            ranges.iter().any(|range| range.as_deref() == Some(format!("bytes={split}-").as_str())),
            "Range header bytes={split}- tidak dikirim: {ranges:?}"
        );
    }

    #[tokio::test]
    async fn server_ignoring_range_restarts_from_zero_and_succeeds() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::ZERO, false).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec.clone());
        tokio::fs::create_dir_all(manager.model_dir().join("onnx"))
            .await
            .unwrap();
        // A stale prefix with different bytes must not corrupt the result when
        // the server replies 200 instead of 206.
        tokio::fs::write(
            manager.part_path("onnx/model_quantized.onnx"),
            b"stale-bytes",
        )
        .await
        .unwrap();

        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Done, DownloadState::Failed]).await;
        assert_eq!(manager.progress().state, DownloadState::Done, "{:?}", manager.progress());
        assert_eq!(
            tokio::fs::read(manager.file_path("onnx/model_quantized.onnx"))
                .await
                .unwrap(),
            MODEL_BYTES
        );
    }

    #[tokio::test]
    async fn follow_redirect_response_keeps_the_range_header() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::ZERO, true).await;
        let model_request = model_path(&spec, &spec.files[0]);
        let target = format!("/mirror/{}", spec.files[0].path);
        let mirror_file = Box::leak(format!("mirror/{}", spec.files[0].path).into_boxed_str());
        let tokenizer_request = model_path(&spec, &spec.files[1]);
        let tokenizer_mirror = Box::leak(format!("mirror/{}", spec.files[1].path).into_boxed_str());
        // Rebuild the server state with a mirror route plus a redirect from
        // the canonical Hugging Face path.
        drop(server);
        let mut redirects = HashMap::new();
        redirects.insert(model_request.clone(), target);
        redirects.insert(
            tokenizer_request.clone(),
            format!("/mirror/{}", spec.files[1].path),
        );
        let files: HashMap<String, Vec<u8>> = [
            (mirror_file.to_string(), MODEL_BYTES.to_vec()),
            (tokenizer_mirror.to_string(), TOKENIZER_BYTES.to_vec()),
        ]
        .into_iter()
        .collect();
        let state = TestServer {
            files: Arc::new(files),
            delay: Duration::ZERO,
            support_range: true,
            ignore_range_paths: Arc::new(HashSet::new()),
            redirects: Arc::new(redirects),
            requests: Arc::new(StdMutex::new(Vec::new())),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/{*path}", get(serve_file))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let server = TestServerHandle {
            url: format!("http://{addr}"),
            state,
            task,
        };
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec.clone());
        tokio::fs::create_dir_all(manager.model_dir().join("onnx"))
            .await
            .unwrap();
        tokio::fs::write(
            manager.part_path("onnx/model_quantized.onnx"),
            &MODEL_BYTES[..10],
        )
        .await
        .unwrap();
        let _ = tokenizer_request;

        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Done, DownloadState::Failed]).await;
        assert_eq!(manager.progress().state, DownloadState::Done, "{:?}", manager.progress());
        assert_eq!(
            tokio::fs::read(manager.file_path("onnx/model_quantized.onnx"))
                .await
                .unwrap(),
            MODEL_BYTES
        );
        let mirror_request = format!("mirror/{}", spec.files[0].path);
        let ranges = server.state.ranges_for(&mirror_request);
        assert!(
            ranges.iter().any(|range| range.is_some()),
            "Range tidak diteruskan lewat redirect: {ranges:?}"
        );
    }

    #[tokio::test]
    async fn cancel_interrupts_a_stalled_download() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::from_secs(10), true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec);
        manager.start_download().unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(manager.cancel_download());
        wait_for_state(&manager, &[DownloadState::Cancelled, DownloadState::Failed]).await;
        assert_eq!(manager.progress().state, DownloadState::Cancelled);
        assert!(!manager.file_path("onnx/model_quantized.onnx").exists());
        assert!(!manager.cancel_download());
    }

    #[tokio::test]
    async fn checksum_mismatch_fails_and_removes_corrupt_download() {
        if !platform_supported() {
            return;
        }
        let mut spec = test_spec();
        spec.files[0].sha256 = "0".repeat(64);
        let server = start_server(server_files(&spec), Duration::ZERO, true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec);
        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Failed, DownloadState::Done]).await;
        let progress = manager.progress();
        assert_eq!(progress.state, DownloadState::Failed);
        assert!(progress.error.unwrap().contains("checksum"));
        assert!(!manager.file_path("onnx/model_quantized.onnx").exists());
        assert!(!manager.part_path("onnx/model_quantized.onnx").exists());
        assert!(!manager.is_ready().await);
    }

    #[tokio::test]
    async fn disk_error_is_reported_as_failed_download() {
        if !platform_supported() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // A regular file where the models directory should be makes
        // create_dir_all fail, emulating an unwritable disk.
        let blocker = dir.path().join("not-a-directory");
        tokio::fs::write(&blocker, b"x").await.unwrap();
        let spec = test_spec();
        let manager = ModelManager::new(blocker, "http://127.0.0.1:9", spec);
        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Failed, DownloadState::Done]).await;
        let progress = manager.progress();
        assert_eq!(progress.state, DownloadState::Failed);
        assert!(
            progress
                .error
                .as_deref()
                .is_some_and(|error| error.contains("disk") || error.contains("direktori")),
            "{progress:?}"
        );
    }

    #[test]
    fn disk_full_io_error_is_mapped_to_a_clear_message() {
        let error = std::io::Error::new(std::io::ErrorKind::StorageFull, "no space");
        let mapped = io_failure(error);
        match mapped {
            AttemptError::Fatal(message) => assert!(message.contains("ruang disk")),
            AttemptError::Cancelled => panic!("tidak boleh dibatalkan"),
        }
    }

    #[tokio::test]
    async fn only_one_download_runs_at_a_time() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::from_secs(10), true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec);
        manager.start_download().unwrap();
        let second = manager.start_download();
        assert!(second.is_err());
        assert!(manager.cancel_download());
        wait_for_state(&manager, &[DownloadState::Cancelled, DownloadState::Failed]).await;
    }

    #[test]
    fn state_machine_covers_unavailable_and_download_states() {
        assert_eq!(
            classify_state(false, true, ProviderKind::Native),
            ModelState::Unavailable
        );
        assert_eq!(
            classify_state(true, false, ProviderKind::Native),
            ModelState::NotDownloaded
        );
        assert_eq!(
            classify_state(true, true, ProviderKind::Api),
            ModelState::Inactive
        );
        assert_eq!(
            classify_state(true, true, ProviderKind::Native),
            ModelState::Active
        );
    }

    #[tokio::test]
    async fn status_reports_not_downloaded_inactive_active_and_delete() {
        if !platform_supported() {
            return;
        }
        let spec = test_spec();
        let server = start_server(server_files(&spec), Duration::ZERO, true).await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, spec);
        let pool = crate::db::test_pool().await.unwrap();
        let status = manager
            .status(&pool, ProviderKind::Api, "http://127.0.0.1:9")
            .await
            .unwrap();
        assert_eq!(status.state, ModelState::NotDownloaded);
        assert!(!status.model_present);

        manager.start_download().unwrap();
        wait_for_state(&manager, &[DownloadState::Done, DownloadState::Failed]).await;
        assert_eq!(manager.progress().state, DownloadState::Done);

        let status = manager
            .status(&pool, ProviderKind::Api, "http://127.0.0.1:9")
            .await
            .unwrap();
        assert_eq!(status.state, ModelState::Inactive);
        assert!(status.manifest_valid);
        assert!(status.model_present);

        manager.activate(&pool).await.unwrap();
        let active = manager
            .status(&pool, ProviderKind::Api, "http://127.0.0.1:9")
            .await
            .unwrap();
        assert_eq!(active.state, ModelState::Active);
        assert!(active.active);
        assert_eq!(active.provider, ProviderKind::Native);

        manager.delete(&pool).await.unwrap();
        let deleted = manager
            .status(&pool, ProviderKind::Api, "http://127.0.0.1:9")
            .await
            .unwrap();
        assert_eq!(deleted.state, ModelState::NotDownloaded);
        assert_eq!(
            selected_provider(&pool, ProviderKind::Native).await,
            ProviderKind::Api
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn ollama_detection_reports_running_and_has_bge_m3() {
        let tags = json!({
            "models": [
                {"name": "bge-m3:latest", "model": "bge-m3:latest", "capabilities": ["embedding"]},
                {"name": "llama3:latest", "model": "llama3:latest"}
            ]
        });
        let server = start_server(
            vec![("api/tags", serde_json::to_vec(&tags).unwrap())],
            Duration::ZERO,
            true,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().to_path_buf(), &server.url, test_spec());
        let status = manager.detect_ollama(&server.url).await;
        assert!(status.running);
        assert!(status.has_bge_m3);
        assert_eq!(status.models.len(), 2);

        let missing = manager.detect_ollama("http://127.0.0.1:9").await;
        assert!(!missing.running);
        assert!(!missing.has_bge_m3);
    }
}
