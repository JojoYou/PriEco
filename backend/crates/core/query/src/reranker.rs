//! # Reranker
//!
//! [RERANKER] (BGE) scores how well a passage answers a query.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31

/*
  Import system libraries
*/
use std::sync::Arc;
use std::time::Instant;

/*
  Import external libraries
*/
use ahash::{AHashMap, RandomState};
use ndarray::{Array2, CowArray};
use once_cell::sync::Lazy;
use ort::{
    Environment, ExecutionProvider, GraphOptimizationLevel, LoggingLevel, Session, SessionBuilder,
    Value,
};
use parking_lot::RwLock;
use rayon::{ThreadPool, ThreadPoolBuilder};
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

/*
  Import own libraries
*/
use prieco_core_base::work::{self, Work, WorkMeter};
use prieco_core_base::{BGE_MODEL, colors, get_datetime};

/*
  Reranker
*/
/// Tokenizer of [prieco_core_base::BGE_MODEL].
pub static BGE_TOKENIZER: &[u8] = include_bytes!("../../../../data/bge/tokenizer.json");
/// BGE reranker.
pub static RERANKER: Lazy<Reranker> = Lazy::new(Reranker::new);
/// Max entries of [Reranker::scores] before it's cleared.
const SCORE_CACHE_ITEMS: usize = 200_000;

/// Cross encoder scoring how well a passage answers a query.
pub struct Reranker {
    /// ONNX session on CUDA.
    pub session: Arc<Session>,
    /// Single thread running the session, so there is only one CUDA context.
    pub gpu_thread: Arc<ThreadPool>,
    /// Tokenizer, max 512 tokens.
    pub tokenizer: Arc<Tokenizer>,
    /// Hash of query and passage → score.
    pub scores: RwLock<AHashMap<u64, f32>>,
    /// Hasher of [Reranker::scores] keys.
    pub hasher: RandomState,
}

impl Reranker {
    /// Loads [prieco_core_base::BGE_MODEL] on CUDA.
    ///
    /// # Panics
    ///
    /// If model or tokenizer can't be loaded, or the GPU thread can't start.
    pub fn new() -> Self {
        let environment = Environment::builder()
            .with_name("reranker")
            .with_log_level(LoggingLevel::Warning)
            .build()
            .unwrap()
            .into_arc();

        let session = SessionBuilder::new(&environment)
            .expect("Failed to create SessionBuilder")
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .expect("Failed to set optimization level")
            .with_execution_providers([ExecutionProvider::CUDA(
                ort::execution_providers::CUDAExecutionProviderOptions {
                    enable_cuda_graph: false,
                    arena_extend_strategy:
                        ort::execution_providers::ArenaExtendStrategy::SameAsRequested,
                    ..Default::default()
                },
            )])
            .expect("Failed to attach CUDA provider")
            .with_model_from_file(BGE_MODEL)
            .expect("Failed to load BGE model");

        let mut tokenizer = Tokenizer::from_bytes(BGE_TOKENIZER).unwrap();

        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_to_multiple_of: Some(64),
            ..Default::default()
        }));

        if let Err(e) = tokenizer.with_truncation(Some(TruncationParams {
            max_length: 256,
            ..Default::default()
        })) {
            println!(
                "{} {}Failed to set tokenizer truncation!{} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                e
            );
        };

        Self {
            session: Arc::new(session),
            gpu_thread: Arc::new(
                ThreadPoolBuilder::new()
                    .num_threads(1)
                    .thread_name(|_| String::from("reranker"))
                    .build()
                    .expect("Failed to create reranker thread"),
            ),
            tokenizer: Arc::new(tokenizer),
            scores: RwLock::new(AHashMap::new()),
            hasher: RandomState::new(),
        }
    }

    /// Scores passages for a query in one batch.
    ///
    /// # Arguments
    ///
    /// * `query` - Query.
    /// * `passages` - Texts to score.
    /// * `meter` - Counts tokens and GPU time, only for benchmark indexes.
    ///
    /// # Returns
    ///
    /// Score per passage, same order. Higher is better.
    ///
    /// # Errors
    ///
    /// If model fails.
    pub async fn score_batch(
        &self,
        query: &str,
        passages: &[String],
        meter: Option<Arc<WorkMeter>>,
    ) -> Result<Vec<f32>, Box<dyn std::error::Error + Send + Sync>> {
        if passages.is_empty() {
            return Ok(Vec::new());
        }

        let keys: Vec<u64> = passages
            .iter()
            .map(|p| self.hasher.hash_one((query, p.as_str())))
            .collect();
        let mut results: Vec<Option<f32>> = {
            let cache = self.scores.read();
            keys.iter().map(|k| cache.get(k).copied()).collect()
        };

        let missing: Vec<usize> = (0..passages.len())
            .filter(|&i| results[i].is_none())
            .collect();
        if missing.is_empty() {
            return Ok(results.into_iter().flatten().collect());
        }

        let query = query.to_string();
        let passages: Vec<String> = missing.iter().map(|&i| passages[i].clone()).collect();

        let session = self.session.clone();
        let gpu_thread = self.gpu_thread.clone();
        let tokenizer = self.tokenizer.clone();

        let scores = tokio::task::spawn_blocking(
            move || -> Result<Vec<f32>, Box<dyn std::error::Error + Send + Sync>> {
                let batch_size = passages.len();

                let input_pairs: Vec<(&str, &str)> = passages
                    .iter()
                    .map(|p| (query.as_str(), p.as_str()))
                    .collect();

                let encodings = tokenizer
                    .encode_batch(input_pairs, true)
                    .map_err(|e| e.to_string())?;

                let seq_len = encodings[0].get_ids().len();

                let mut ids = Vec::with_capacity(batch_size * seq_len);
                let mut mask = Vec::with_capacity(batch_size * seq_len);

                for enc in &encodings {
                    ids.extend(enc.get_ids().iter().map(|&x| x as i64));
                    mask.extend(enc.get_attention_mask().iter().map(|&x| x as i64));
                }

                let input_ids_arr = Array2::from_shape_vec((batch_size, seq_len), ids).unwrap();
                let attention_mask_arr =
                    Array2::from_shape_vec((batch_size, seq_len), mask).unwrap();

                let input_ids = CowArray::from(input_ids_arr).into_dyn();
                let attention_mask = CowArray::from(attention_mask_arr).into_dyn();

                gpu_thread.install(|| {
                    let input_ids_val = Value::from_array(session.allocator(), &input_ids).unwrap();
                    let attention_mask_val =
                        Value::from_array(session.allocator(), &attention_mask).unwrap();

                    work::add(
                        meter.as_deref(),
                        Work::RerankTokens,
                        (batch_size * seq_len) as u64,
                    );
                    let gpu_start = Instant::now();
                    let outputs = session.run(vec![input_ids_val, attention_mask_val])?;
                    work::add(
                        meter.as_deref(),
                        Work::GpuNs,
                        gpu_start.elapsed().as_nanos() as u64,
                    );

                    let scores_tensor = outputs[0].try_extract::<f32>()?;
                    let view = scores_tensor.view();

                    let mut results = Vec::with_capacity(batch_size);
                    if view.ndim() == 2 {
                        for i in 0..batch_size {
                            results.push(view[[i, 0]]);
                        }
                    } else {
                        for i in 0..batch_size {
                            results.push(view[[i]]);
                        }
                    }

                    Ok(results)
                })
            },
        )
        .await??;

        let mut cache = self.scores.write();
        if cache.len() > SCORE_CACHE_ITEMS {
            cache.clear();
        }

        for (&i, score) in missing.iter().zip(scores) {
            cache.insert(keys[i], score);
            results[i] = Some(score);
        }

        Ok(results.into_iter().flatten().collect())
    }
}

impl Default for Reranker {
    fn default() -> Self {
        Self::new()
    }
}
