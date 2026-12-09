//! # Embedder
//!
//! [EmbeddingService] turns text into a vector.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-09

/*
  Import system libraries
*/
use std::sync::Arc;
use std::time::Instant;

/*
  Import external libraries
*/
use ndarray::{Array, CowArray, IxDyn};
use ort::Session;
use ort::tensor::OrtOwnedTensor;
use tokenizers::Tokenizer;
use tokio::task;

/*
  Import own libraries
*/
use prieco_core_base::work::{self, Work, WorkMeter};

/*
 Vector embeder
*/
/// Tokenizer of [prieco_core_base::EMBED_MODEL].
pub static VECTOR_EMBEDDING_TOKENIZER: &[u8] = include_bytes!("../../../../data/tokenizer.json");

/// Turns text into a vector with [prieco_core_base::EMBED_MODEL].
#[derive(Clone)]
pub struct EmbeddingService {
    /// Text tokenizer.
    pub tokenizer: Arc<tokio::sync::Mutex<Tokenizer>>,
    /// ONNX session.
    pub model: Arc<tokio::sync::Mutex<Session>>,
}

impl EmbeddingService {
    /// Embeds query.
    ///
    /// Runs on a blocking thread. Vector is mean of token vectors, not normalized.
    ///
    /// # Arguments
    ///
    /// * `query` - Text.
    /// * `meter` - Counts tokens and GPU time, only for benchmark indexes.
    ///
    /// # Returns
    ///
    /// Vector of [prieco_core_base::VECTOR_DIM] values.
    ///
    /// # Errors
    ///
    /// If tokenization or model fails.
    pub async fn embed_query(
        &self,
        query: &str,
        meter: Option<Arc<WorkMeter>>,
    ) -> Result<Vec<f32>, Box<dyn std::error::Error + Send + Sync>> {
        let query = query.to_string();
        let tokenizer = self.tokenizer.clone();
        let model = self.model.clone();

        task::spawn_blocking(
            move || -> Result<Vec<f32>, Box<dyn std::error::Error + Send + Sync>> {
                let tokenizer_guard = tokio::runtime::Handle::current().block_on(tokenizer.lock());

                let encoding = tokenizer_guard
                    .encode(query, true)
                    .map_err(|e| format!("Tokenization failed: {}", e))?;

                let token_ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
                let attention_mask: Vec<i64> = encoding
                    .get_attention_mask()
                    .iter()
                    .map(|&v| v as i64)
                    .collect();

                let type_ids: Vec<i64> =
                    encoding.get_type_ids().iter().map(|&v| v as i64).collect();

                let shape = [1, token_ids.len()];
                work::add(meter.as_deref(), Work::EmbedTokens, token_ids.len() as u64);
                let cow_input_ids = CowArray::from(
                    Array::from_shape_vec(IxDyn(&shape), token_ids)
                        .map_err(|e| format!("Failed to create input_ids array: {}", e))?,
                );
                let cow_attention_masks = CowArray::from(
                    Array::from_shape_vec(IxDyn(&shape), attention_mask.clone())
                        .map_err(|e| format!("Failed to create attention_mask array: {}", e))?,
                );

                let cow_type_ids = CowArray::from(
                    Array::from_shape_vec(IxDyn(&shape), type_ids)
                        .map_err(|e| format!("Failed to create type_ids array: {}", e))?,
                );

                let embedder = tokio::runtime::Handle::current().block_on(model.lock());

                let input_tensor_ids = ort::Value::from_array(embedder.allocator(), &cow_input_ids)
                    .map_err(|e| format!("Failed to create input tensor: {}", e))?;
                let input_tensor_attention_mask =
                    ort::Value::from_array(embedder.allocator(), &cow_attention_masks)
                        .map_err(|e| format!("Failed to create attention mask tensor: {}", e))?;

                let input_tensor_type_ids =
                    ort::Value::from_array(embedder.allocator(), &cow_type_ids)
                        .map_err(|e| format!("Failed to create type_ids tensor: {}", e))?;

                let gpu_start = Instant::now();
                let outputs: Vec<ort::Value<'static>> = embedder
                    .run(vec![
                        input_tensor_ids,
                        input_tensor_attention_mask,
                        input_tensor_type_ids,
                    ])
                    .map_err(|e| format!("Model inference failed: {}", e))?;
                work::add(
                    meter.as_deref(),
                    Work::GpuNs,
                    gpu_start.elapsed().as_nanos() as u64,
                );

                let tensor: OrtOwnedTensor<f32, _> = outputs[0]
                    .try_extract()
                    .map_err(|e| format!("Failed to extract output tensor: {}", e))?;

                let view = tensor.view();
                let shape = view.shape();
                let hidden_size = shape[2];

                let batch_row = view.outer_iter().next().ok_or("No embedding row found")?;

                let mut sum_vec = vec![0.0f32; hidden_size];
                let mut token_count = 0.0f32;

                for (j, token_vec) in batch_row.outer_iter().enumerate() {
                    if attention_mask[j] == 1 {
                        for k in 0..hidden_size {
                            sum_vec[k] += token_vec[k];
                        }
                        token_count += 1.0;
                    }
                }

                // Average
                if token_count > 0.0 {
                    for val in &mut sum_vec[..hidden_size] {
                        *val /= token_count;
                    }
                }

                Ok(sum_vec)
            },
        )
        .await?
    }
}
