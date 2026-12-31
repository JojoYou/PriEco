//! # Dataset Index
//!
//! Builds and opens the own index of a [Dataset], see [crate::dataset].
//! Pages get the crawler limits: title 60, description 160 and content 500 characters.

/*
  Import system libraries
*/
use std::{
    collections::HashSet,
    fs::{File, create_dir_all, read_dir, remove_dir_all, write},
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
    time::Instant,
};

/*
  Import external libraries
*/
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
use super::{BoxError, Dataset, Doc, download};
use prieco_core::ingest;
use prieco_core::{
    EmbeddingService, PriecoIndex, TANTIVY_HEAP_SIZE, TANTIVY_WRITER_THREADS, VECTOR_DIM, colors,
    file_exists, get_datetime, icons, url_to_id,
};

/*
  Constants
*/
/// Documents per inserter '.zip'.
const DOCS_PER_ZIP: usize = 100_000;
/// Crawler limits, so benchmark pages look like pages of the official index.
/// Longer title and description end with '...' within the limit.
const TITLE_CHARS: usize = 60;
const DESCRIPTION_CHARS: usize = 160;
const CONTENT_CHARS: usize = 500;

/// Documents embedded in one model run.
const EMBED_BATCH: usize = 128;
/// Characters of 'title body' that are embedded.
const EMBED_CHARS: usize = 500;
/// Tokens the embedded text is truncated to.
const EMBED_TOKENS: usize = 64;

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
    if !download::run(&dataset.data_dir(), dataset.files).await {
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
                "{} {}{}: Failed to build {} index: {}{}",
                get_datetime(),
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
                "{} {}{}: {} index task crashed: {}{}",
                get_datetime(),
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
    ingest::run_in(&dataset.import_dir(), index, &writer)?;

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
        ingest::merge_tantivy(index, &writer);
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
        ingest::merge_bucket(*bucket_id, &index.vector_path)?;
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

        // Crawler limits
        // Title like the crawler cuts it, body whitespace collapsed and cut
        let title = clean(&doc.title);
        let title = if title.chars().count() > TITLE_CHARS {
            format!(
                "{}...",
                title.chars().take(TITLE_CHARS - 3).collect::<String>()
            )
        } else {
            title
        };
        let body: String = clean(&doc.body)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(CONTENT_CHARS)
            .collect();

        batch.push(Doc { title, body, ..doc });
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
            "{} {}{}: Skipped {} duplicate urls{}",
            get_datetime(),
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

        let description: String = if doc.body.chars().count() > DESCRIPTION_CHARS {
            format!(
                "{}...",
                doc.body
                    .chars()
                    .take(DESCRIPTION_CHARS - 3)
                    .collect::<String>()
            )
        } else {
            doc.body.clone()
        };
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
