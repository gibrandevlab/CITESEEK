// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Built-in ONNX embedding backend for `bge-m3` (XLM-R sentence encoder).
//!
//! Inference runs on the ONNX Runtime prebuilt archive pulled in by `ort`'s
//! `download-binaries` feature and linked statically (never `load-dynamic`, so
//! the stale `onnxruntime.dll` in Windows' System32 cannot be picked up).
//! Tokenization uses the `tokenizers` crate with its default feature set
//! disabled, so no C/C++ toolchain is required.
//!
//! Model files are the ones pinned by [`crate::model_download::bge_m3_spec`];
//! the ONNX model and tokenizer are never embedded in the binary. The session
//! is loaded lazily once and shared through a `OnceCell`. A plain forward pass
//! produces the token-level `last_hidden_state` (3D) for bge-m3; the CLS token
//! is pooled, while a 2D embedding output is used as-is. Both are L2
//! normalized. bge-m3 takes no query/passage prefix, so `is_query` is ignored.
//!
//! The whole backend is behind the `native-embedding` Cargo feature (default
//! on). With it off — or on a target without a prebuilt ONNX Runtime archive —
//! the provider and model manager report "tidak tersedia di platform ini".
use async_trait::async_trait;

use crate::embedding_provider::{EmbeddingOutput, EmbeddingProvider, ProviderKind};
use crate::errors::AppError;

pub const DEFAULT_MAX_LENGTH: usize = 512;
#[allow(dead_code)]
pub const MAX_MAX_LENGTH: usize = 8192;
/// Upper end of the 8–16 range: big enough to amortize inference, small enough
/// to keep padding overhead reasonable.
pub const BATCH_SIZE: usize = 16;

/// Whether this build and target can run the native backend: the Cargo feature
/// is on and `ort-sys` ships a prebuilt ONNX Runtime archive for the target
/// (Windows x64, Linux x64, and Apple Silicon macOS as of ort 2.0.0-rc.15).
pub fn platform_supported() -> bool {
    target_supported(
        cfg!(feature = "native-embedding"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn target_supported(feature_enabled: bool, os: &str, arch: &str) -> bool {
    feature_enabled
        && matches!(
            (os, arch),
            ("windows", "x86_64") | ("macos", "aarch64") | ("linux", "x86_64")
        )
}

/// Pooling + L2 normalization of a model output tensor.
///
/// - 3D `[batch, seq, hidden]` (`last_hidden_state`): take the CLS token
///   `[:, 0, :]` of every sequence.
/// - 2D `[batch, hidden]` (sentence embedding output): use every row.
pub fn pool_and_normalize(shape: &[i64], data: &[f32]) -> Result<Vec<Vec<f32>>, String> {
    if shape.iter().any(|&dim| dim < 0) {
        return Err(format!("bentuk output memiliki dimensi negatif: {shape:?}"));
    }
    let (batch, hidden, stride) = match shape {
        [batch, hidden] => (*batch as usize, *hidden as usize, *hidden as usize),
        [batch, seq, hidden] => {
            let stride = (*seq as usize)
                .checked_mul(*hidden as usize)
                .ok_or_else(|| format!("bentuk output terlalu besar: {shape:?}"))?;
            (*batch as usize, *hidden as usize, stride)
        }
        _ => return Err(format!("peringkat output tidak didukung: {shape:?}")),
    };
    if batch == 0 || hidden == 0 {
        return Err(format!("bentuk output kosong: {shape:?}"));
    }
    let expected = batch
        .checked_mul(stride)
        .ok_or_else(|| format!("bentuk output terlalu besar: {shape:?}"))?;
    if data.len() != expected {
        return Err(format!(
            "jumlah elemen {} tidak cocok dengan bentuk {shape:?}",
            data.len()
        ));
    }
    let mut vectors = Vec::with_capacity(batch);
    for index in 0..batch {
        let start = index * stride;
        vectors.push(l2_normalize(&data[start..start + hidden])?);
    }
    Ok(vectors)
}

fn l2_normalize(vector: &[f32]) -> Result<Vec<f32>, String> {
    let sum: f64 = vector
        .iter()
        .map(|&value| f64::from(value) * f64::from(value))
        .sum();
    let norm = sum.sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return Err("vektor embedding nol atau tidak valid".to_string());
    }
    let scale = (1.0 / norm) as f32;
    Ok(vector.iter().map(|&value| value * scale).collect())
}

/// Cosine similarity between two equally sized vectors, for the ignored
/// cross-lingual tests. Vectors returned by [`NativeEmbeddingProvider`] are
/// already normalized, so this is a dot product.
#[cfg(test)]
fn cosine(left: &[f32], right: &[f32]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

/// Native provider. Cloning is cheap; the loaded session lives in an `Arc`
/// shared through a `OnceCell` inside the provider.
#[derive(Clone)]
pub struct NativeEmbeddingProvider {
    model: String,
    max_length: usize,
    #[cfg(feature = "native-embedding")]
    engine: std::sync::Arc<tokio::sync::OnceCell<std::sync::Arc<Engine>>>,
}

impl NativeEmbeddingProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            max_length: DEFAULT_MAX_LENGTH,
            #[cfg(feature = "native-embedding")]
            engine: std::sync::Arc::new(tokio::sync::OnceCell::new()),
        }
    }

    /// Truncation limit in tokens (default [`DEFAULT_MAX_LENGTH`], clamped to
    /// `1..=MAX_MAX_LENGTH`).
    #[allow(dead_code)]
    pub fn with_max_length(mut self, max_length: usize) -> Self {
        self.max_length = max_length.clamp(1, MAX_MAX_LENGTH);
        self
    }

    #[allow(dead_code)]
    pub fn max_length(&self) -> usize {
        self.max_length
    }
}

#[async_trait]
impl EmbeddingProvider for NativeEmbeddingProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Native
    }

    fn model_id(&self) -> &str {
        &self.model
    }

    async fn embed(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        // bge-m3 takes no query/passage prefix.
        let _ = is_query;
        if texts.is_empty() {
            return Ok(EmbeddingOutput {
                vectors: Vec::new(),
                model: self.model.clone(),
            });
        }
        #[cfg(not(feature = "native-embedding"))]
        {
            let _ = texts;
            Err(AppError::External(
                "model embedding native tidak tersedia di platform ini".to_string(),
            ))
        }
        #[cfg(feature = "native-embedding")]
        {
            if !platform_supported() {
                return Err(AppError::External(
                    "model embedding native tidak tersedia di platform ini".to_string(),
                ));
            }
            let engine = self.load_engine().await?;
            let texts = texts.to_vec();
            let vectors = tokio::task::spawn_blocking(move || engine.embed_texts(&texts))
                .await
                .map_err(|err| AppError::Internal(format!("task embedding native gagal: {err}")))??;
            Ok(EmbeddingOutput {
                vectors,
                model: self.model.clone(),
            })
        }
    }
}

#[cfg(feature = "native-embedding")]
impl NativeEmbeddingProvider {
    async fn load_engine(&self) -> Result<std::sync::Arc<Engine>, AppError> {
        self.engine
            .get_or_try_init(|| async {
                let model_id = self.model.clone();
                let max_length = self.max_length;
                let engine = tokio::task::spawn_blocking(move || {
                    load_engine(&model_id, max_length)
                })
                .await
                .map_err(|err| {
                    AppError::Internal(format!("task memuat model embedding native gagal: {err}"))
                })??;
                Ok::<std::sync::Arc<Engine>, AppError>(std::sync::Arc::new(engine))
            })
            .await
            .cloned()
    }
}

#[cfg(feature = "native-embedding")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputRole {
    InputIds,
    AttentionMask,
    TokenTypeIds,
}

#[cfg(feature = "native-embedding")]
struct InputSpec {
    name: String,
    role: InputRole,
}

#[cfg(feature = "native-embedding")]
struct Engine {
    /// `Session::run` takes `&mut self`; the mutex serializes inference.
    session: std::sync::Mutex<ort::session::Session>,
    tokenizer: tokenizers::Tokenizer,
    max_length: usize,
    inputs: Vec<InputSpec>,
    output_name: String,
    pad_id: u32,
    pad_token: String,
}

/// `ort` allows only one environment per process, so it is initialized once
/// and shared by every engine (and every provider instance) in this process.
#[cfg(feature = "native-embedding")]
static ENVIRONMENT: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
    std::sync::OnceLock::new();

#[cfg(feature = "native-embedding")]
fn environment() -> Result<&'static ort::environment::Environment, AppError> {
    ENVIRONMENT
        .get_or_init(|| {
            ort::init()
                .build()
                .map_err(|err| format!("gagal menginisialisasi ONNX Runtime: {err}"))
        })
        .as_ref()
        .map_err(|message| AppError::Internal(message.clone()))
}

#[cfg(feature = "native-embedding")]
fn ort_error(context: &str, err: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("{context}: {err}"))
}

#[cfg(feature = "native-embedding")]
fn load_engine(model_id: &str, max_length: usize) -> Result<Engine, AppError> {
    use ort::session::builder::GraphOptimizationLevel;
    use ort::session::Session;

    if model_id != crate::model_download::NATIVE_MODEL_ID {
        return Err(AppError::BadRequest(format!(
            "model embedding native tidak didukung: {model_id}"
        )));
    }
    let spec = crate::model_download::bge_m3_spec();
    let directory = crate::model_download::models_dir().join(&spec.id);
    let model_path = spec
        .files
        .iter()
        .find(|file| file.path.ends_with(".onnx"))
        .map(|file| directory.join(&file.path))
        .ok_or_else(|| AppError::Internal("spesifikasi model tidak memuat file ONNX".to_string()))?;
    let tokenizer_path = spec
        .files
        .iter()
        .find(|file| file.path.ends_with("tokenizer.json"))
        .map(|file| directory.join(&file.path))
        .ok_or_else(|| {
            AppError::Internal("spesifikasi model tidak memuat tokenizer.json".to_string())
        })?;
    if !model_path.is_file() {
        return Err(AppError::BadRequest(format!(
            "model embedding native belum diunduh: {}",
            model_path.display()
        )));
    }
    if !tokenizer_path.is_file() {
        return Err(AppError::BadRequest(format!(
            "tokenizer model embedding native belum diunduh: {}",
            tokenizer_path.display()
        )));
    }

    let tokenizer = tokenizers::from_file(&tokenizer_path)
        .map_err(|err| ort_error("gagal memuat tokenizer model native", err))?;
    let pad_id = tokenizer
        .get_padding()
        .map(|padding| padding.pad_id)
        .or_else(|| tokenizer.token_to_id("<pad>"))
        .unwrap_or(1);
    let pad_token = tokenizer
        .id_to_token(pad_id)
        .unwrap_or_else(|| "<pad>".to_string());

    let environment = environment()?;
    let threads = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        / 2;
    let threads = threads.max(1);
    let session = Session::builder(&environment)
        .map_err(|err| ort_error("gagal membuat session ONNX Runtime", err))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|err| ort_error("gagal mengatur optimization level", err))?
        .with_intra_threads(threads)
        .map_err(|err| ort_error("gagal mengatur intra-op threads", err))?
        .commit_from_file(&model_path)
        .map_err(|err| ort_error("gagal memuat model ONNX native", err))?;

    // Inputs/outputs come from the session; only the roles the model declares
    // are fed, and token_type_ids is supplied only when the model asks for it.
    let mut inputs = Vec::new();
    for input in session.inputs() {
        let name = input.name().to_string();
        let role = match name.as_str() {
            "input_ids" => InputRole::InputIds,
            "attention_mask" => InputRole::AttentionMask,
            "token_type_ids" => InputRole::TokenTypeIds,
            other => {
                return Err(AppError::Internal(format!(
                    "input model embedding native tidak dikenal: {other}"
                )));
            }
        };
        inputs.push(InputSpec { name, role });
    }
    if !inputs.iter().any(|input| input.role == InputRole::InputIds) {
        return Err(AppError::Internal(
            "model embedding native tidak memiliki input input_ids".to_string(),
        ));
    }
    if !inputs
        .iter()
        .any(|input| input.role == InputRole::AttentionMask)
    {
        return Err(AppError::Internal(
            "model embedding native tidak memiliki input attention_mask".to_string(),
        ));
    }
    let output_name = session
        .outputs()
        .first()
        .map(|output| output.name().to_string())
        .ok_or_else(|| AppError::Internal("model embedding native tidak memiliki output".to_string()))?;

    Ok(Engine {
        session: std::sync::Mutex::new(session),
        tokenizer,
        max_length,
        inputs,
        output_name,
        pad_id,
        pad_token,
    })
}

#[cfg(feature = "native-embedding")]
impl Engine {
    fn embed_texts(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AppError> {
        // Sort by length so each batch pads to a similar length, then restore
        // the caller's order.
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by_key(|&index| texts[index].len());
        let mut results: Vec<Vec<f32>> = vec![Vec::new(); texts.len()];
        for chunk in order.chunks(BATCH_SIZE) {
            let batch: Vec<String> = chunk.iter().map(|&index| texts[index].clone()).collect();
            let vectors = self.embed_batch(&batch)?;
            for (slot, vector) in chunk.iter().zip(vectors) {
                results[*slot] = vector;
            }
        }
        Ok(results)
    }

    fn embed_batch(&self, batch: &[String]) -> Result<Vec<Vec<f32>>, AppError> {
        use ort::value::Tensor;
        use tokenizers::{EncodeOptions, PaddingParams, TruncationParams};

        let padding = PaddingParams::batch_longest()
            .with_pad_id(self.pad_id)
            .with_pad_token(self.pad_token.clone());
        let options = EncodeOptions::default()
            .with_padding(padding)
            .with_truncation(TruncationParams::new(self.max_length));
        let encodings = self
            .tokenizer
            .encode(batch.to_vec(), &options)
            .wait()
            .map_err(|err| ort_error("tokenisasi teks gagal", err))?;
        if encodings.len() != batch.len() {
            return Err(AppError::Internal(format!(
                "jumlah hasil tokenisasi {} tidak cocok dengan jumlah input {}",
                encodings.len(),
                batch.len()
            )));
        }
        let batch_size = encodings.len();
        let seq_len = encodings
            .iter()
            .map(|encoding| encoding.len())
            .max()
            .unwrap_or(0);
        if batch_size == 0 || seq_len == 0 {
            return Err(AppError::BadRequest(
                "teks kosong tidak dapat di-embed".to_string(),
            ));
        }

        let mut ids = Vec::with_capacity(batch_size * seq_len);
        let mut masks = Vec::with_capacity(batch_size * seq_len);
        let mut type_ids = Vec::with_capacity(batch_size * seq_len);
        for encoding in &encodings {
            let encoding_ids = encoding.ids();
            if encoding_ids.len() != seq_len {
                return Err(AppError::Internal(
                    "padding tokenisasi tidak seragam dalam satu batch".to_string(),
                ));
            }
            ids.extend(encoding_ids.iter().map(|&id| i64::from(id)));
            let mask = encoding.attention_mask();
            for position in 0..seq_len {
                masks.push(mask.map(|values| i64::from(values[position])).unwrap_or(1));
            }
            let types = encoding.type_ids();
            for position in 0..seq_len {
                type_ids.push(types.map(|values| i64::from(values[position])).unwrap_or(0));
            }
        }

        let shape = vec![batch_size as i64, seq_len as i64];
        let mut inputs: Vec<(String, ort::session::SessionInputValue<'static>)> =
            Vec::with_capacity(self.inputs.len());
        for spec in &self.inputs {
            let data = match spec.role {
                InputRole::InputIds => &ids,
                InputRole::AttentionMask => &masks,
                InputRole::TokenTypeIds => &type_ids,
            };
            let tensor = Tensor::from_array((shape.clone(), data.clone()))
                .map_err(|err| ort_error(&format!("gagal membuat tensor {}", spec.name), err))?;
            inputs.push((spec.name.clone(), tensor.into()));
        }

        let mut session = self.session.lock().map_err(|_| {
            AppError::Internal("session embedding native tidak dapat dikunci".to_string())
        })?;
        let outputs = session
            .run(inputs)
            .map_err(|err| ort_error("inferensi model embedding native gagal", err))?;
        let value = outputs.get(self.output_name.as_str()).ok_or_else(|| {
            AppError::Internal(format!(
                "output model embedding native tidak ditemukan: {}",
                self.output_name
            ))
        })?;
        let (output_shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|err| ort_error("gagal membaca output embedding native", err))?;
        pool_and_normalize(output_shape, data).map_err(AppError::Internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pools_cls_token_from_3d_last_hidden_state_and_normalizes() {
        // batch=2, seq=3, hidden=2. Token 0 of each sequence is the CLS token.
        let shape = [2, 3, 2];
        let data = [
            3.0, 4.0, 9.0, 9.0, 8.0, 8.0, // batch 0: CLS [3, 4]
            0.0, 5.0, 7.0, 1.0, 6.0, 2.0, // batch 1: CLS [0, 5]
        ];
        let vectors = pool_and_normalize(&shape, &data).unwrap();
        assert_eq!(vectors.len(), 2);
        assert!((vectors[0][0] - 0.6).abs() < 1e-6);
        assert!((vectors[0][1] - 0.8).abs() < 1e-6);
        assert!((vectors[1][0]).abs() < 1e-6);
        assert!((vectors[1][1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn normalizes_rows_of_2d_embedding_output() {
        let shape = [2, 2];
        let data = [1.0, 1.0, 0.0, -2.0];
        let vectors = pool_and_normalize(&shape, &data).unwrap();
        assert_eq!(vectors.len(), 2);
        assert!((vectors[0][0] - vectors[0][1]).abs() < 1e-6);
        let norm: f32 = vectors[0].iter().map(|value| value * value).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
        assert!((vectors[1][0]).abs() < 1e-6);
        assert!((vectors[1][1] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_unsupported_output_shapes() {
        assert!(pool_and_normalize(&[2], &[1.0, 2.0]).is_err());
        assert!(pool_and_normalize(&[1, 2], &[1.0, 2.0, 3.0]).is_err());
        assert!(pool_and_normalize(&[2, 2], &[0.0, 0.0, 1.0, 1.0]).is_err());
        assert!(pool_and_normalize(&[0, 2], &[]).is_err());
        assert!(pool_and_normalize(&[1, -1, 2], &[]).is_err());
    }

    #[test]
    fn platform_gating_requires_feature_and_prebuilt_target() {
        assert!(!target_supported(false, "windows", "x86_64"));
        assert!(!target_supported(false, "linux", "x86_64"));
        assert!(target_supported(true, "windows", "x86_64"));
        assert!(target_supported(true, "linux", "x86_64"));
        assert!(target_supported(true, "macos", "aarch64"));
        // No prebuilt ONNX Runtime archive in ort 2.0.0-rc.15 for these.
        assert!(!target_supported(true, "macos", "x86_64"));
        assert!(!target_supported(true, "windows", "aarch64"));
        assert!(!target_supported(true, "linux", "aarch64"));
        // The live check must agree with the feature actually compiled in.
        assert_eq!(
            platform_supported(),
            cfg!(feature = "native-embedding")
                && target_supported(true, std::env::consts::OS, std::env::consts::ARCH)
        );
    }

    #[test]
    fn max_length_defaults_to_512_and_clamps_to_8192() {
        let provider = NativeEmbeddingProvider::new("bge-m3");
        assert_eq!(provider.max_length(), 512);
        assert_eq!(
            NativeEmbeddingProvider::new("bge-m3")
                .with_max_length(8192)
                .max_length(),
            8192
        );
        assert_eq!(
            NativeEmbeddingProvider::new("bge-m3")
                .with_max_length(999_999)
                .max_length(),
            8192
        );
        assert_eq!(
            NativeEmbeddingProvider::new("bge-m3")
                .with_max_length(0)
                .max_length(),
            1
        );
    }

    #[cfg(feature = "native-embedding")]
    mod model_tests {
        use super::*;
        use crate::model_download::NATIVE_MODEL_ID;

        fn provider() -> NativeEmbeddingProvider {
            NativeEmbeddingProvider::new(NATIVE_MODEL_ID)
        }

        fn assert_close_to_unit_norm(vector: &[f32]) {
            let norm: f32 = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!(
                (norm - 1.0).abs() < 1e-4,
                "norm vektor {norm} tidak mendekati 1"
            );
        }

        // Run manually after the model has been downloaded into the models
        // folder: `cargo test native_embedding -- --ignored`.
        #[tokio::test]
        #[ignore = "butuh model bge-m3 terunduh di folder models"]
        async fn embedding_dimension_is_1024_and_norm_is_one() {
            let provider = provider();
            let output = provider
                .embed(
                    &["Embedding kalimat dengan model bge-m3".to_string()],
                    false,
                )
                .await
                .unwrap();
            assert_eq!(output.model, NATIVE_MODEL_ID);
            assert_eq!(output.vectors.len(), 1);
            assert_eq!(output.vectors[0].len(), 1024);
            assert_close_to_unit_norm(&output.vectors[0]);
        }

        #[tokio::test]
        #[ignore = "butuh model bge-m3 terunduh di folder models"]
        async fn similar_cross_language_sentences_beat_unrelated_ones() {
            let provider = provider();
            let texts = [
                "Pembelajaran mesin mendalam digunakan untuk pengenalan gambar".to_string(),
                "Deep learning models are used for image recognition".to_string(),
                "Cara memasak rendang daging sapi yang empuk".to_string(),
                "The stock market fell sharply after the earnings report".to_string(),
            ];
            let output = provider.embed(&texts, false).await.unwrap();
            let vectors = &output.vectors;
            assert_eq!(vectors.len(), 4);
            for vector in vectors {
                assert_eq!(vector.len(), 1024);
                assert_close_to_unit_norm(vector);
            }
            let similar_id_en = cosine(&vectors[0], &vectors[1]);
            let unrelated_id = cosine(&vectors[0], &vectors[2]);
            let unrelated_en = cosine(&vectors[0], &vectors[3]);
            let en_unrelated = cosine(&vectors[1], &vectors[3]);
            assert!(
                similar_id_en > unrelated_id && similar_id_en > unrelated_en && similar_id_en > en_unrelated,
                "cosine mirip {similar_id_en} harus lebih tinggi: tidak terkait {unrelated_id}/{unrelated_en}/{en_unrelated}"
            );
        }
    }
}
