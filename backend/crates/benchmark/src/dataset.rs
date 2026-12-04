//! # Dataset
//!
//! Benchmark pipeline shared by every dataset. A [Dataset] only says where its files are
//! and how to read its corpus, the rest is the same for all of them.
//! Searching is done by the web crate, this file prepares the index, the queries and writes TREC run files.
//!
//! ## Architecture
//!
//! 1. [**Prepare**:][prepare] Download, set up and index, returns the opened index.
//!     * [**Download**:][download::run] [Dataset::files] into [Dataset::dir].
//!     * [**Setup**:][Dataset::setup] Dataset own step, e.g. unzip and convert to TREC files.
//!     * [**Index**:][build_index] Once, until 'indexed.txt' exists.
//!     * [**Convert**:][convert] [Dataset::corpus] into inserter '.zip' files.
//!     * [**Embed**:][embed_batch] Document vectors, same model and recipe.
//!     * [**Merge**:][merge_index] Tantivy segments and IVF buckets, ignores 'dont_merge.txt'.
//! 2. [**Queries**:][read_queries] Judged queries of one [QuerySet].
//! 3. [**Docids**:][load_docids] Result url → dataset docid.
//! 4. [**Run file**:][write_run] Ranked docids in TREC format for scoring.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-04
//! * Last Modified: 2026-12-04
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fs::{File, create_dir_all, read_dir, remove_dir_all, rename, write},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

/*
  Import external libraries
*/
use flate2::read::GzDecoder;
use ndarray::{Array, CowArray, IxDyn, s};
use ort::{Session, Value, tensor::OrtOwnedTensor};
use parking_lot::Mutex;
use tantivy::merge_policy::NoMergePolicy;
use tokenizers::{Encoding, Tokenizer, TruncationParams};
use tokio::task::spawn_blocking;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/*
  Import own libraries
*/
use crate::download;
use prieco_core::{
    EmbeddingService, PriecoIndex, TANTIVY_HEAP_SIZE, TANTIVY_WRITER_THREADS, VECTOR_DIM, colors,
    file_exists, globals::icons, url_to_id,
};
use prieco_insert::db_insert;

/*
  Constants
*/
/// Documents per inserter '.zip'.
const DOCS_PER_ZIP: usize = 100_000;
/// Body characters used as description.
const DESCRIPTION_CHARS: usize = 300;

/// Documents embedded in one model run.
const EMBED_BATCH: usize = 128;
/// Characters of 'title body' that are embedded.
const EMBED_CHARS: usize = 500;
/// Tokens the embedded text is truncated to.
const EMBED_TOKENS: usize = 64;

/// Run name in TREC run files.
const RUN_TAG: &str = "prieco";

/*
  Types
*/
/// Error of every dataset step.
pub type BoxError = Box<dyn Error + Send + Sync>;

/// Query set: name, queries file, qrels file. Files are in [Dataset::dir].
///
/// * Name is unique over all datasets, `make benchmark SETS="..."` selects by it.
/// * Queries file: 'qid \t query' per line, may be '.gz'.
/// * Qrels file: 'qid Q0 docid grade' per line, may be '.gz'.
pub type QuerySet = (&'static str, &'static str, &'static str);

/// One corpus document.
pub struct Doc {
    /// Dataset docid, the one qrels name.
    pub id: String,
    /// Url PriEco indexes, unique in the dataset.
    pub url: String,
    pub title: String,
    pub body: String,
}

/// One benchmark dataset.
pub struct Dataset {
    /// Name in logs and '.zip' files.
    pub name: &'static str,
    /// Everything of the dataset, relative to the repo root.
    pub dir: &'static str,
    /// Language of documents and queries.
    pub lang: &'static str,
    /// Urls downloaded into [Dataset::dir].
    pub files: &'static [&'static str],
    /// Query sets searched on the index.
    pub sets: &'static [QuerySet],
    /// Runs after the download, before indexing. Must skip work that is done.
    pub setup: fn(&Dataset) -> Result<(), BoxError>,
    /// Passes every corpus document to the callback.
    pub corpus: fn(&Dataset, &mut dyn FnMut(Doc) -> Result<(), BoxError>) -> Result<(), BoxError>,
}

impl Dataset {
    /// Path of a file in [Dataset::dir].
    pub fn path(&self, file: &str) -> PathBuf {
        Path::new(self.dir).join(file)
    }

    /// Own [PriecoIndex] of the dataset.
    fn index_dir(&self) -> String {
        format!("{}/index", self.dir)
    }

    /// Inserter '.zip' files made from the corpus.
    fn import_dir(&self) -> String {
        format!("{}/import", self.dir)
    }

    /// Url → docid, one 'url \t docid' per line.
    fn docids_file(&self) -> PathBuf {
        self.path("docids.tsv")
    }

    /// Exists when indexing finished.
    fn indexed_file(&self) -> PathBuf {
        self.path("indexed.txt")
    }
}

/// [Dataset::setup] of datasets that need none.
pub fn no_setup(_: &Dataset) -> Result<(), BoxError> {
    Ok(())
}

/// Downloads a dataset and opens its index, building it on the first run.
///
/// Indexing is heavy disk work, so it runs on a blocking thread.
/// Later runs find everything cached and only open the index.
///
/// # Arguments
///
/// * `dataset` - Dataset to prepare.
/// * `service` - Embedder of the running PriEco, used for document vectors.
///
/// # Returns
///
/// The opened benchmark index.
///
/// `None` when the download, setup or indexing failed, the error is printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub async fn prepare(
    dataset: &'static Dataset,
    service: &EmbeddingService,
) -> Option<Arc<PriecoIndex>> {
    // Download dataset
    // May be already cached
    if !download::run(dataset.dir, dataset.files).await {
        return None;
    }

    // Open index
    let service = service.clone();
    let opened = spawn_blocking(move || -> Result<PriecoIndex, String> {
        (dataset.setup)(dataset).map_err(|e| e.to_string())?;
        let index = PriecoIndex::open(&dataset.index_dir());
        if !file_exists(dataset.indexed_file()) {
            build_index(dataset, &index, &service).map_err(|e| e.to_string())?;
        }
        merge_index(dataset, &index).map_err(|e| e.to_string())?;
        Ok(index)
    })
    .await;

    match opened {
        Ok(Ok(index)) => Some(Arc::new(index)),
        Ok(Err(e)) => {
            eprintln!(
                "{}{}: Failed to build {} index: {}{}",
                icons::BENCHMARK,
                colors::RED,
                dataset.name,
                e,
                colors::RESET,
            );
            None
        }
        Err(e) => {
            eprintln!(
                "{}{}: {} index task crashed: {}{}",
                icons::BENCHMARK,
                colors::RED,
                dataset.name,
                e,
                colors::RESET,
            );
            None
        }
    }
}

/// Loads the url → docid map written by [convert].
///
/// Qrels and run files name documents only by docid, never by url.
/// Keys are [url_to_id] hashes, smaller than millions of url strings.
///
/// # Arguments
///
/// * `dataset` - Prepared dataset.
///
/// # Returns
///
/// Hashmap of url id and docid.
///
/// An empty map when the docids file can't be read, the error is printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn load_docids(dataset: &Dataset) -> HashMap<u64, String> {
    let path = dataset.docids_file();
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "{}{}: Failed to open {}: {}{}",
                icons::BENCHMARK,
                colors::RED,
                path.display(),
                e,
                colors::RESET,
            );
            return HashMap::new();
        }
    };

    let mut docids: HashMap<u64, String> = HashMap::new();
    for line in BufReader::with_capacity(1 << 20, file)
        .lines()
        .map_while(Result::ok)
    {
        if let Some((url, docid)) = line.split_once('\t') {
            docids.insert(url_to_id(url), docid.to_string());
        }
    }

    docids
}

/// Writes ranked results as a TREC run file.
///
/// A run file is the standard results format of TREC: the ranking of a system per query.
/// Tools like 'trec_eval' compare it against qrels to compute nDCG@10 or MRR@10.
///
/// One line per result: 'qid Q0 docid rank score prieco'.
/// Results without a docid are skipped, a docid only counts once per query.
///
/// # Arguments
///
/// * `dataset` - Dataset the results are from.
/// * `name` - Query set name, the file is 'run_<name>.trec' in [Dataset::dir].
/// * `results` - (qid, ranked (url, score)) per query.
/// * `docids` - Map from [load_docids].
///
/// # Returns
///
/// None. Errors are printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn write_run(
    dataset: &Dataset,
    name: &str,
    results: &[(String, Vec<(String, f32)>)],
    docids: &HashMap<u64, String>,
) {
    let path = format!("{}/run_{}.trec", dataset.dir, name);

    // Atomic swap
    let tmp_path = format!("{}.tmp", path);
    let mut out = BufWriter::new(match File::create(&tmp_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "{}{}: atomic swap:{} {}",
                icons::BENCHMARK,
                colors::RED,
                colors::RESET,
                e
            );
            return;
        }
    });

    // Write to file
    for (qid, ranked) in results {
        let mut seen: HashSet<&str> = HashSet::with_capacity(ranked.len());
        let mut rank: usize = 0;

        for (url, score) in ranked {
            let Some(docid) = docids.get(&url_to_id(url)) else {
                continue;
            };
            if !seen.insert(docid.as_str()) {
                continue;
            }

            rank += 1;
            if let Err(e) = writeln!(out, "{} Q0 {} {} {} {}", qid, docid, rank, score, RUN_TAG) {
                eprintln!(
                    "{}{}: weteln:{} {}",
                    icons::BENCHMARK,
                    colors::RED,
                    colors::RESET,
                    e
                );
            };
        }
    }
    if let Err(e) = out.flush() {
        eprintln!(
            "{}{}: flush:{} {}",
            icons::BENCHMARK,
            colors::RED,
            colors::RESET,
            e
        );
    };

    // Swap
    if let Err(e) = rename(&tmp_path, &path) {
        eprintln!(
            "{}{}: rename:{} {}",
            icons::BENCHMARK,
            colors::RED,
            colors::RESET,
            e
        );
    };

    println!(
        "{}{}: Wrote {}!{}",
        icons::BENCHMARK,
        colors::GREEN,
        path,
        colors::RESET,
    );
}

/// Reads queries that have judgements.
///
/// Qrels (query relevance judgments) are human ratings, 'qid Q0 docid relevance' per line.
///
/// # Arguments
///
/// * `dataset` - Dataset of the query set.
/// * `queries_file` - 'qid \t query' in [Dataset::dir].
/// * `qrels_file` - Qrels in [Dataset::dir], first column is qid.
///
/// # Returns
///
/// Vector of (qid, query).
///
/// # Errors
///
/// If a file can't be read.
pub fn read_queries(
    dataset: &Dataset,
    queries_file: &str,
    qrels_file: &str,
) -> Result<Vec<(String, String)>, BoxError> {
    // Judged query ids
    let mut judged: HashSet<String> = HashSet::new();
    for line in open_text(&dataset.path(qrels_file))?.lines() {
        if let Some(qid) = line?.split_whitespace().next() {
            judged.insert(qid.to_string());
        }
    }

    // Queries
    let mut queries: Vec<(String, String)> = Vec::with_capacity(judged.len());
    for line in open_text(&dataset.path(queries_file))?.lines() {
        let line = line?;
        if let Some((qid, query)) = line.split_once('\t')
            && judged.contains(qid)
        {
            queries.push((qid.to_string(), query.to_string()));
        }
    }

    Ok(queries)
}

/// Opens a text file for line reading, '.gz' is decompressed.
///
/// # Arguments
///
/// * `path` - File to open.
///
/// # Returns
///
/// Buffered reader of the text.
///
/// # Errors
///
/// If the file can't be opened.
pub fn open_text(path: &Path) -> Result<Box<dyn BufRead>, BoxError> {
    let file = File::open(path)?;
    Ok(if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::with_capacity(1 << 20, GzDecoder::new(file)))
    } else {
        Box::new(BufReader::with_capacity(1 << 20, file))
    })
}

/* Helper functions */

/// Converts the corpus and inserts it into the dataset index.
///
/// The index is local, the official index and its globals are never touched.
/// When done, 'indexed.txt' is created so it runs only once.
///
/// # Arguments
///
/// * `dataset` - Dataset to index.
/// * `index` - Opened dataset index.
/// * `service` - Embedder for document vectors.
///
/// # Returns
///
/// `Ok(())` when the index is complete.
///
/// # Errors
///
/// * Corpus can't be read or converted.
/// * Tantivy writer can't be created.
/// * Inserter failed.
///
/// # Panics
///
/// If the index can't be opened. Start-up only.
fn build_index(
    dataset: &Dataset,
    index: &PriecoIndex,
    service: &EmbeddingService,
) -> Result<(), BoxError> {
    let start = Instant::now();

    // Convert corpus to inserter format
    let converted = convert(dataset, service)?;

    if converted == 0 {
        return Err(format!("No documents converted from {}", dataset.name).into());
    }

    println!(
        "{}: Converted {} docs of {} in {:.3}s",
        icons::BENCHMARK,
        converted,
        dataset.name,
        start.elapsed().as_secs_f64(),
    );

    // Own writer
    let writer = Mutex::new(
        index
            .tantivy
            .writer_with_num_threads(TANTIVY_WRITER_THREADS, TANTIVY_HEAP_SIZE)?,
    );

    // Fill index
    db_insert::run_in(&dataset.import_dir(), index, &writer)?;

    // Mark as done
    write(dataset.indexed_file(), "")?;

    println!(
        "{}{}: {} indexed in {:.3}s!{}",
        icons::BENCHMARK,
        colors::GREEN,
        dataset.name,
        start.elapsed().as_secs_f64(),
        colors::RESET,
    );

    Ok(())
}

/// Merges the dataset index, even when the official index skips merging.
///
/// The inserter only merges when 'dont_merge.txt' is missing, that switch is for the official index.
/// IVF search reads only merged 'bucket_*.bin.zst', so 'staging_*.bin' left unmerged are never searched.
/// Runs on every [prepare], does nothing when there is one segment and no staging file.
///
/// # Arguments
///
/// * `dataset` - Dataset of the index.
/// * `index` - Opened dataset index.
///
/// # Returns
///
/// `Ok(())` when Tantivy has one segment and every staging file is merged.
///
/// # Errors
///
/// * Vector dir can't be read.
/// * Tantivy writer can't be created or segments can't be read.
/// * A bucket merge failed.
///
/// # Panics
///
/// If the Tantivy commit fails.
fn merge_index(dataset: &Dataset, index: &PriecoIndex) -> Result<(), BoxError> {
    let start = Instant::now();

    // Tantivy
    if index.tantivy.searchable_segment_ids()?.len() > 1 {
        let writer = index
            .tantivy
            .writer_with_num_threads(TANTIVY_WRITER_THREADS, TANTIVY_HEAP_SIZE)?;
        writer.set_merge_policy(Box::new(NoMergePolicy));

        let writer = Mutex::new(writer);
        db_insert::merge_tantivy(index, &writer);
        writer.into_inner().wait_merging_threads()?;
    }

    // Vector buckets
    let mut staging: Vec<usize> = Vec::new();
    for entry in read_dir(&index.vector_path)? {
        let name = entry?.file_name();
        if let Some(bucket_id) = name
            .to_string_lossy()
            .strip_prefix("staging_")
            .and_then(|rest| rest.strip_suffix(".bin"))
            .and_then(|id| id.parse::<usize>().ok())
        {
            staging.push(bucket_id);
        }
    }

    for (done, bucket_id) in staging.iter().enumerate() {
        db_insert::merge_bucket(*bucket_id, &index.vector_path)?;
        if (done + 1).is_multiple_of(100) || done + 1 == staging.len() {
            println!(
                "{}: Merged {}/{} buckets",
                icons::BENCHMARK,
                done + 1,
                staging.len()
            );
        }
    }

    println!(
        "{}{}: {} index merged in {:.3}s!{}",
        icons::BENCHMARK,
        colors::GREEN,
        dataset.name,
        start.elapsed().as_secs_f64(),
        colors::RESET,
    );

    Ok(())
}

/// Streams [Dataset::corpus] into inserter '.zip' files.
///
/// Writes one '.zip' per [DOCS_PER_ZIP] documents into the import dir
/// and a url → docid map into the docids file.
/// PriEco indexes urls, the map translates results back to docids the qrels know.
/// Fields the dataset doesn't have get neutral values, so only text relevance is measured.
/// A url seen before is skipped, the inserter would drop it anyway.
/// Documents are buffered and embedded per [EMBED_BATCH], see [write_batch].
///
/// # Arguments
///
/// * `dataset` - Dataset to convert.
/// * `service` - Embedder for document vectors.
///
/// # Returns
///
/// Number of converted documents.
///
/// # Errors
///
/// * Corpus can't be read.
/// * Import dir or a '.zip' can't be written.
/// * Tokenizer truncation can't be set or embedding failed.
///
/// # Panics
///
/// Only if system runs out of memory.
fn convert(dataset: &Dataset, service: &EmbeddingService) -> Result<usize, BoxError> {
    let import_dir = dataset.import_dir();
    if Path::new(&import_dir).exists() {
        remove_dir_all(&import_dir)?;
    }
    create_dir_all(&import_dir)?;

    let mut docids = BufWriter::new(File::create(dataset.docids_file())?);

    let mut tokenizer: Tokenizer = service.tokenizer.blocking_lock().clone();
    tokenizer.with_truncation(Some(TruncationParams {
        max_length: EMBED_TOKENS,
        ..Default::default()
    }))?;

    let mut batch: Vec<Doc> = Vec::with_capacity(EMBED_BATCH);
    let mut seen_urls: HashSet<u64> = HashSet::new();
    let mut zip: Option<ZipWriter<File>> = None;
    let mut converted: usize = 0;
    let mut duplicates: usize = 0;

    (dataset.corpus)(dataset, &mut |doc: Doc| -> Result<(), BoxError> {
        if !seen_urls.insert(url_to_id(&doc.url)) {
            duplicates += 1;
            return Ok(());
        }

        batch.push(Doc {
            title: clean(&doc.title),
            body: clean(&doc.body),
            ..doc
        });
        if batch.len() == EMBED_BATCH {
            write_batch(
                dataset,
                service,
                &tokenizer,
                &mut batch,
                &mut zip,
                &mut docids,
                &mut converted,
            )?;
        }
        Ok(())
    })?;

    if !batch.is_empty() {
        write_batch(
            dataset,
            service,
            &tokenizer,
            &mut batch,
            &mut zip,
            &mut docids,
            &mut converted,
        )?;
    }

    if let Some(last_zip) = zip.take() {
        last_zip.finish()?;
    }
    docids.flush()?;

    if duplicates > 0 {
        println!(
            "{}{}: Skipped {} duplicate urls{}",
            icons::BENCHMARK,
            colors::YELLOW,
            duplicates,
            colors::RESET,
        );
    }

    Ok(converted)
}

/// Removes what breaks an inserter record: the '<-->' separator and line breaks.
fn clean(text: &str) -> String {
    text.replace("<-->", " ").replace(['\n', '\r'], " ")
}

/// Embeds buffered documents and writes them as inserter records.
///
/// A new '.zip' is started every [DOCS_PER_ZIP] documents.
/// Embedded text is 'title body', cut to [EMBED_CHARS] characters.
/// The model is locked only for one batch, so user queries can still be embedded.
///
/// # Arguments
///
/// * `dataset` - Dataset of the documents.
/// * `service` - Embedder, only its model is used.
/// * `tokenizer` - Tokenizer truncated to [EMBED_TOKENS].
/// * `batch` - Documents, empty afterwards.
/// * `zip` - Current '.zip', replaced when full.
/// * `docids` - Writer of the url → docid map.
/// * `converted` - Documents written so far, increased per document.
///
/// # Returns
///
/// `Ok(())` when every document of the batch is written.
///
/// # Errors
///
/// * Embedding failed.
/// * A '.zip' or the docid map can't be written.
fn write_batch(
    dataset: &Dataset,
    service: &EmbeddingService,
    tokenizer: &Tokenizer,
    batch: &mut Vec<Doc>,
    zip: &mut Option<ZipWriter<File>>,
    docids: &mut BufWriter<File>,
    converted: &mut usize,
) -> Result<(), BoxError> {
    let texts: Vec<String> = batch
        .iter()
        .map(|doc| {
            format!("{} {}", doc.title, doc.body)
                .chars()
                .take(EMBED_CHARS)
                .collect()
        })
        .collect();

    let vectors = {
        let model = service.model.blocking_lock();
        embed_batch(tokenizer, &model, texts)?
    };

    for (doc, vector) in batch.drain(..).zip(vectors) {
        if converted.is_multiple_of(DOCS_PER_ZIP) {
            if let Some(full_zip) = zip.take() {
                full_zip.finish()?;
            }

            let zip_path = format!(
                "{}/{}_{:04}.zip",
                dataset.import_dir(),
                dataset.name,
                *converted / DOCS_PER_ZIP
            );
            let mut new_zip = ZipWriter::new(File::create(zip_path)?);
            new_zip.start_file(
                "docs.txt",
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .large_file(true),
            )?;
            *zip = Some(new_zip);
        }

        let description: String = doc.body.chars().take(DESCRIPTION_CHARS).collect();
        let has_500_words = doc.body.split_whitespace().count() >= 500;
        let record = format!(
            "{}<-->{}<-->{}<-->{}<--><--><--><-->false<--><-->{}<--><-->[0, 0, 0, 0]<-->0<-->0<-->5<-->false<-->{}<-->{}\n",
            doc.url, doc.title, description, doc.body, dataset.lang, has_500_words, vector
        );

        // Write
        if let Some(current_zip) = zip.as_mut() {
            current_zip.write_all(record.as_bytes())?;
        }
        writeln!(docids, "{}\t{}", doc.url, doc.id)?;

        *converted += 1;
        if converted.is_multiple_of(100_000) {
            println!(
                "{}: Converted {} of {}",
                icons::BENCHMARK,
                converted,
                dataset.name
            );
        }
    }

    Ok(())
}

/// Embeds texts in one model run.
///
/// Vector is the mean of unpadded token vectors, L2 normalized for cosine search.
///
/// # Arguments
///
/// * `tokenizer` - Tokenizer of [prieco_core::EMBED_MODEL], with padding and truncation.
/// * `model` - Loaded [prieco_core::EMBED_MODEL].
/// * `texts` - Texts to embed, not empty.
///
/// # Returns
///
/// One vector of [VECTOR_DIM] values per text, as space separated string.
///
/// # Errors
///
/// If tokenization, tensor creation or the model fails.
fn embed_batch(
    tokenizer: &Tokenizer,
    model: &Session,
    texts: Vec<String>,
) -> Result<Vec<String>, BoxError> {
    let encodings = tokenizer.encode_batch(texts, true)?;
    let (batch, seq) = (encodings.len(), encodings[0].len());
    let flat = |field: fn(&Encoding) -> &[u32]| -> Vec<i64> {
        encodings
            .iter()
            .flat_map(|encoding| field(encoding).iter().map(|&v| v as i64))
            .collect()
    };

    let mask = flat(Encoding::get_attention_mask);
    let ids = CowArray::from(Array::from_shape_vec(
        IxDyn(&[batch, seq]),
        flat(Encoding::get_ids),
    )?);
    let mask_array = CowArray::from(Array::from_shape_vec(IxDyn(&[batch, seq]), mask.clone())?);
    let type_ids = CowArray::from(Array::from_shape_vec(
        IxDyn(&[batch, seq]),
        flat(Encoding::get_type_ids),
    )?);

    let outputs = model.run(vec![
        Value::from_array(model.allocator(), &ids)?,
        Value::from_array(model.allocator(), &mask_array)?,
        Value::from_array(model.allocator(), &type_ids)?,
    ])?;
    let tensor: OrtOwnedTensor<f32, _> = outputs[0].try_extract()?;
    let view = tensor.view();

    let mut vectors: Vec<String> = Vec::with_capacity(batch);
    for i in 0..batch {
        // Mean pooling
        let mut sum = vec![0f32; VECTOR_DIM];
        let mut count = 0f32;
        for j in 0..seq {
            if mask[i * seq + j] == 1 {
                for (s, &t) in sum.iter_mut().zip(view.slice(s![i, j, ..]).iter()) {
                    *s += t;
                }
                count += 1.0;
            }
        }
        let mean: Vec<f32> = sum.iter().map(|v| v / count.max(1.0)).collect();

        // L2 normalize
        let norm = mean.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
        vectors.push(
            mean.iter()
                .map(|v| (v / norm).to_string())
                .collect::<Vec<String>>()
                .join(" "),
        );
    }

    Ok(vectors)
}
