//! # Vector index
//!
//! IVF centroids ([VECTOR_CENTROPOIDS]), on GPU with the `cuda` feature.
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
use std::error::Error;
use std::sync::Arc;
#[cfg(feature = "cuda")]
use std::{
    io::{Cursor, Read},
    path::Path,
    time::Instant,
};

/*
  Import external libraries
*/
#[cfg(feature = "cuda")]
use cudarc::{
    cublas::{CudaBlas, Gemm, GemmConfig, StridedBatchedConfig, sys::cublasOperation_t},
    driver::{CudaContext, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PushKernelArg},
    nvrtc::compile_ptx,
};
use once_cell::sync::Lazy;
#[cfg(feature = "cuda")]
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
#[cfg(feature = "cuda")]
use zstd::decode_all;

/*
  Import own libraries
*/
use prieco_core_base::work::WorkMeter;
#[cfg(feature = "cuda")]
use prieco_core_base::{
    ID_SIZE, RECORD_SIZE,
    work::{self, Work},
};

/*
  Inserter
*/
/// Directory with '.zip' files for the inserter.
pub const INSERTER_IMPORT_DIR: &str = "/tmp/res_imp";
/// IVF centroids: count (u32), dims (u32), then f32 values.
pub static CENTROPOIDS_BIN: &[u8] = include_bytes!("../../../../data/ivf/centroids.bin");

/// IVF centroids on GPU.
pub static VECTOR_CENTROPOIDS: Lazy<Arc<CentroidIndex>> =
    Lazy::new(|| Arc::new(CentroidIndex::new(CENTROPOIDS_BIN).unwrap()));
/// IVF centroids loaded on GPU, with CUDA kernels.
///
/// Assigns vectors to buckets and searches buckets.
#[cfg(feature = "cuda")]
pub struct CentroidIndex {
    ctx: Arc<CudaContext>,
    stream: Arc<CudaStream>,
    blas: CudaBlas,
    centroids_gpu: CudaSlice<f32>,
    num_centroids: usize,
    dims: usize,
    normalize_fn: cudarc::driver::CudaFunction,
    argmax_fn: cudarc::driver::CudaFunction,
    topk_fn: cudarc::driver::CudaFunction,
}

#[cfg(feature = "cuda")]
impl CentroidIndex {
    /// Loads centroids to GPU and compiles kernels.
    ///
    /// # Errors
    ///
    /// If data is short or CUDA fails.
    fn new(data: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let mut cursor = Cursor::new(data);
        let mut buf = [0u8; 4];

        cursor.read_exact(&mut buf)?;
        let num_centroids = u32::from_le_bytes(buf) as usize;
        cursor.read_exact(&mut buf)?;
        let dims = u32::from_le_bytes(buf) as usize;

        let mut floats = vec![0f32; num_centroids * dims];
        for val in floats.iter_mut() {
            let mut b = [0u8; 4];
            cursor.read_exact(&mut b)?;
            *val = f32::from_le_bytes(b);
        }

        let ctx = CudaContext::new(0)?;
        let stream = ctx.default_stream();
        let mut centroids_gpu = unsafe { stream.alloc::<f32>(floats.len())? };
        stream.memcpy_htod(&floats, &mut centroids_gpu)?;
        let blas = CudaBlas::new(stream.clone())?;

        let kernel_src = r#"
extern "C" __global__ void normalize_rows(
    float* data,
    int rows,
    int cols
) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= rows) return;

    float* row = data + (long long)i * cols;
    float norm = 0.0f;
    for (int j = 0; j < cols; j++) {
        norm += row[j] * row[j];
    }
    norm = sqrtf(norm);
    if (norm < 1e-10f) norm = 1e-10f;
    for (int j = 0; j < cols; j++) {
        row[j] /= norm;
    }
}

extern "C" __global__ void row_argmax(
    const float* sims,
    int* argmax,
    int num_centroids,
    int batch_size
) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= batch_size) return;

    const float* row = sims + (long long)i * num_centroids;
    float best_val = -1e38f;
    int best_idx = 0;
    for (int j = 0; j < num_centroids; j++) {
        float v = row[j];
        if (v > best_val) {
            best_val = v;
            best_idx = j;
        }
    }
    argmax[i] = best_idx;
}
extern "C" __global__ void topk_argmax(
    const float* sims,
    int* top_k_indices,
    int num_centroids,
    int num_queries,
    int T
) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= num_queries) return;

    const float* row = sims + (long long)i * num_centroids;
    int   best_idx[32];

    for (int t = 0; t < T; t++) {
        float bv = -1e38f;
        int   bi = 0;
        for (int j = 0; j < num_centroids; j++) {
            bool already = false;
            for (int p = 0; p < t; p++) if (best_idx[p] == j) { already = true; break; }
            if (!already && row[j] > bv) { bv = row[j]; bi = j; }
        }
        best_idx[t] = bi;
    }
    for (int t = 0; t < T; t++) {
        top_k_indices[(long long)i * T + t] = best_idx[t];
    }
}
"#;

        let ptx = compile_ptx(kernel_src)?;
        let module = ctx.load_module(ptx)?;
        let normalize_fn = module.load_function("normalize_rows")?;
        let argmax_fn = module.load_function("row_argmax")?;
        let topk_fn = module.load_function("topk_argmax")?;

        println!("✅ Centroids loaded to GPU: {}x{}", num_centroids, dims);
        Ok(CentroidIndex {
            ctx,
            stream,
            blas,
            centroids_gpu,
            num_centroids,
            dims,
            normalize_fn,
            argmax_fn,
            topk_fn,
        })
    }

    /// Bucket of every vector: the centroid with highest cosine similarity.
    ///
    /// # Arguments
    ///
    /// * `vectors` - Vectors of [prieco_core_base::VECTOR_DIM].
    ///
    /// # Returns
    ///
    /// Bucket id per vector, same order.
    ///
    /// # Errors
    ///
    /// If CUDA fails.
    pub fn assign_batch(
        &self,
        vectors: &[Vec<f32>],
    ) -> Result<Vec<usize>, Box<dyn Error + Send + Sync>> {
        let batch_size = vectors.len();
        let dims = self.dims;

        // FLATTEN (CPU)
        let flat: Vec<f32> = vectors.iter().flatten().copied().collect();

        // COPY H→D
        let mut queries_gpu = unsafe { self.stream.alloc::<f32>(flat.len())? };
        self.stream.memcpy_htod(&flat, &mut queries_gpu)?;

        // NORMALIZE ON GPU
        let threads = 256u32;
        let blocks = ((batch_size as u32) + threads - 1) / threads;
        let cfg = LaunchConfig {
            grid_dim: (blocks, 1, 1),
            block_dim: (threads, 1, 1),
            shared_mem_bytes: 0,
        };
        let rows_i32 = batch_size as i32;
        let cols_i32 = dims as i32;
        unsafe {
            let mut builder = self.stream.launch_builder(&self.normalize_fn);
            builder.arg(&mut queries_gpu);
            builder.arg(&rows_i32);
            builder.arg(&cols_i32);
            builder.launch(cfg)?;
        }
        self.stream.synchronize()?;

        // ALLOC SIM BUFFER
        let mut sims_gpu = self
            .stream
            .alloc_zeros::<f32>(batch_size * self.num_centroids)?;

        // GEMM
        unsafe {
            self.blas.gemm(
                GemmConfig {
                    transa: cublasOperation_t::CUBLAS_OP_T,
                    transb: cublasOperation_t::CUBLAS_OP_N,
                    m: self.num_centroids as i32,
                    n: batch_size as i32,
                    k: dims as i32,
                    alpha: 1.0f32,
                    lda: dims as i32,
                    ldb: dims as i32,
                    beta: 0.0f32,
                    ldc: self.num_centroids as i32,
                },
                &self.centroids_gpu,
                &queries_gpu,
                &mut sims_gpu,
            )?;
        }
        self.stream.synchronize()?;

        // ARGMAX ON GPU
        let mut argmax_gpu = self.stream.alloc_zeros::<i32>(batch_size)?;
        let num_centroids_i32 = self.num_centroids as i32;
        let batch_size_i32 = batch_size as i32;
        unsafe {
            let mut builder = self.stream.launch_builder(&self.argmax_fn);
            builder.arg(&sims_gpu);
            builder.arg(&mut argmax_gpu);
            builder.arg(&num_centroids_i32);
            builder.arg(&batch_size_i32);
            builder.launch(cfg)?;
        }
        self.stream.synchronize()?;

        // COPY ARGMAX D→H
        let mut argmax_cpu = vec![0i32; batch_size];
        self.stream.memcpy_dtoh(&argmax_gpu, &mut argmax_cpu)?;

        let result: Vec<usize> = argmax_cpu.into_iter().map(|x| x as usize).collect();

        Ok(result)
    }

    /// Searches vector index.
    ///
    /// Finds `t` closest centroids on GPU, then reads their '.bin.zst' buckets
    /// in parallel and scores every vector by cosine similarity on CPU.
    /// Same id in more buckets keeps its best score.
    ///
    /// # Arguments
    ///
    /// * `query` - Query vector.
    /// * `n` - Max results, 0 means all.
    /// * `t` - Buckets to read, max 32.
    /// * `vector_path` - Directory with buckets.
    /// * `meter` - Counts the work, only for benchmark indexes.
    ///
    /// # Returns
    ///
    /// (page id, similarity), best first.
    ///
    /// # Errors
    ///
    /// If CUDA fails.
    ///
    /// # Panics
    ///
    /// If `t` is over 32.
    pub fn search(
        &self,
        query: &[f32],
        n: usize,
        t: usize,
        vector_path: &str,
        meter: Option<&WorkMeter>,
    ) -> Result<Vec<(u64, f32)>, Box<dyn std::error::Error>> {
        assert!(t <= 32, "t must be <=32");
        let gpu_start = Instant::now();
        let dims = self.dims;

        // Upload + normalize query on GPU
        let mut q_gpu = unsafe { self.stream.alloc::<f32>(dims)? };
        self.stream.memcpy_htod(query, &mut q_gpu)?;

        let rows_i32 = 1i32;
        let cols_i32 = dims as i32;
        let cfg1 = LaunchConfig {
            grid_dim: (1, 1, 1),
            block_dim: (256, 1, 1),
            shared_mem_bytes: 0,
        };
        unsafe {
            let mut b = self.stream.launch_builder(&self.normalize_fn);
            b.arg(&mut q_gpu);
            b.arg(&rows_i32);
            b.arg(&cols_i32);
            b.launch(cfg1)?;
        }
        self.stream.synchronize()?;

        // GEMM: sims = centroids^T · query → (num_centroids × 1)
        let mut sims_gpu = self.stream.alloc_zeros::<f32>(self.num_centroids)?;
        unsafe {
            self.blas.gemm(
                GemmConfig {
                    transa: cublasOperation_t::CUBLAS_OP_T,
                    transb: cublasOperation_t::CUBLAS_OP_N,
                    m: self.num_centroids as i32,
                    n: 1i32,
                    k: dims as i32,
                    alpha: 1.0f32,
                    lda: dims as i32,
                    ldb: dims as i32,
                    beta: 0.0f32,
                    ldc: self.num_centroids as i32,
                },
                &self.centroids_gpu,
                &q_gpu,
                &mut sims_gpu,
            )?;
        }
        self.stream.synchronize()?;

        // Top-T argmax on GPU
        let mut topk_gpu = self.stream.alloc_zeros::<i32>(t)?;
        let nc_i32 = self.num_centroids as i32;
        let one_i32 = 1i32;
        let t_i32 = t as i32;
        unsafe {
            let mut b = self.stream.launch_builder(&self.topk_fn);
            b.arg(&sims_gpu);
            b.arg(&mut topk_gpu);
            b.arg(&nc_i32);
            b.arg(&one_i32);
            b.arg(&t_i32);
            b.launch(LaunchConfig {
                grid_dim: (1, 1, 1),
                block_dim: (1, 1, 1),
                shared_mem_bytes: 0,
            })?;
        }
        self.stream.synchronize()?;

        let mut topk_cpu = vec![0i32; t];
        self.stream.memcpy_dtoh(&topk_gpu, &mut topk_cpu)?;
        let centroid_ids: Vec<usize> = topk_cpu.into_iter().map(|x| x as usize).collect();
        work::add(meter, Work::GpuNs, gpu_start.elapsed().as_nanos() as u64);

        // Normalize query on CPU for cosine scan
        let norm: f32 = query.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-10);
        let query_norm: Vec<f32> = query.iter().map(|x| x / norm).collect();

        // Scan probed buckets in parallel, cosine similarity
        let all: Vec<Vec<(u64, f32)>> = centroid_ids
            .par_iter()
            .filter_map(|&cid| {
                let _work = work::span(meter);
                let zst_path = format!("{}/bucket_{:06}.bin.zst", vector_path, cid);
                if !Path::new(&zst_path).exists() {
                    return None;
                }

                if let Ok(meta) = std::fs::metadata(&zst_path) {
                    if meta.len() > 1_073_741_824 {
                        return None;
                    }
                } else {
                    return None; // Skip if we can't read file metadata
                }

                let compressed = {
                    let mut file = std::fs::File::open(&zst_path).ok()?;
                    let mut buf = Vec::new();
                    std::io::Read::read_to_end(&mut file, &mut buf).ok()?;
                    unsafe {
                        libc::posix_fadvise(
                            std::os::fd::AsRawFd::as_raw_fd(&file),
                            0,
                            0,
                            libc::POSIX_FADV_DONTNEED,
                        )
                    };
                    buf
                };

                let data = decode_all(compressed.as_slice()).ok()?;
                let count = data.len() / RECORD_SIZE;
                work::add(meter, Work::IvfBytes, compressed.len() as u64);
                work::add(meter, Work::IvfVectors, count as u64);
                let mut results = Vec::with_capacity(count);

                for i in 0..count {
                    let base = i * RECORD_SIZE;
                    let id = u64::from_le_bytes(data[base..base + ID_SIZE].try_into().unwrap());
                    let slice: &[f32] =
                        bytemuck::cast_slice(&data[base + ID_SIZE..base + RECORD_SIZE]);

                    let dot: f32 = slice
                        .iter()
                        .zip(query_norm.iter())
                        .map(|(v, q)| v * q)
                        .sum();

                    results.push((id, dot));
                }

                Some(results)
            })
            .collect();

        let _work = work::span(meter);
        // Flatten, dedup, sort, truncate
        let mut candidates: Vec<(u64, f32)> = all.into_iter().flatten().collect();
        candidates.sort_unstable_by_key(|(id, _)| *id);
        candidates.dedup_by(|a, b| {
            if a.0 == b.0 {
                if a.1 > b.1 {
                    b.1 = a.1;
                }
                true
            } else {
                false
            }
        });
        candidates.sort_unstable_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        if n > 0 {
            candidates.truncate(n);
        }

        Ok(candidates)
    }
}
/// Placeholder without `cuda` feature. Vector search is off.
#[cfg(not(feature = "cuda"))]
pub struct CentroidIndex;

#[cfg(not(feature = "cuda"))]
impl CentroidIndex {
    /// Prints that CUDA is off.
    pub fn new(_: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        println!("CUDA feature not enabled");
        Ok(Self)
    }

    /// Returns no buckets.
    pub fn assign_batch(&self, _: &[Vec<f32>]) -> Result<Vec<usize>, Box<dyn Error + Send + Sync>> {
        println!("CUDA feature not enabled");
        Ok(Vec::new())
    }

    /// Always an error.
    pub fn search(
        &self,
        _: &[f32],
        _: usize,
        _: usize,
        _: &str,
        _: Option<&WorkMeter>,
    ) -> Result<Vec<(u64, f32)>, Box<dyn std::error::Error>> {
        Err("CUDA feature not enabled".into())
    }
}
