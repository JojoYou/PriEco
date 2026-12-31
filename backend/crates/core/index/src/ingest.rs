//! # Ingest
//!
//! Writes crawled pages from '.zip' files to an index. The inserter job of `prieco_insert` calls it
//! with [INSERTER_IMPORT_DIR][crate::INSERTER_IMPORT_DIR] and [PRIECO_INDEX][crate::PRIECO_INDEX].
//!
//! ## Architecture
//!
//! 1. [**Scan**:][run_in] Collects '.zip' files, checks `PRIECO_MAX_STORAGE` disk limit.
//! 2. [**Parse**:][run_in] Every '.txt' line is one page, 18 fields split by `<-->`.
//!     * Skips pages already in meta storage.
//!     * Skips lines with wrong vector or points length.
//! 3. [**Insert**:][run_in] One page goes to 3 places.
//!     * Meta storage: zstd compressed [WebDocument] JSON, key is [url_to_id].
//!     * Tantivy: searchable fields.
//!     * Vectors: buffered, then [vector_process] writes them to IVF staging files.
//! 4. [**Merge**:][merge_tantivy] Unless [SKIP_MERGE_FILE] exists.
//!     * Tantivy segments into one.
//!     * Meta major compaction.
//!     * [Staging files][merge_bucket] into '.bin.zst' buckets.
//!
//! ## Line Format
//!
//! `url <--> title <--> description <--> content <--> favicon <--> image <--> keywords <--> safe_s
//! <--> html <--> lang <--> loc <--> [confidence, effort, qna, sts] <--> load <--> date <--> intent
//! <--> is_mobile <--> has_500_words <--> vector`
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-03-05
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    collections::HashMap,
    error::Error,
    fs::{File, OpenOptions, create_dir_all, metadata, read_dir, remove_file},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/*
  Import external libraries
*/
use parking_lot::Mutex;
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use tantivy::IndexWriter;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
use zstd::stream::Encoder as ZstdEncoder;

/*
  Import own libraries
*/
use crate::{PriecoIndex, VECTOR_CENTROPOIDS, stem_text};
use prieco_core_base::{
    ID_SIZE, RECORD_SIZE, SKIP_MERGE_FILE, VECTOR_DIM, WebDocument, file_exists, get_datetime,
    get_dir_size, icons, url_to_domain_id, url_to_id,
};
use prieco_core_meta::META_DICTIONARY;

/*
  Constants
*/
/// Vectors held in RAM before they are written to staging files.
pub const MAX_VECTORS_IN_RAM: usize = 250_000;
/// Vectors sent to [VECTOR_CENTROPOIDS] in one assign call.
const BATCH_SIZE_FOR_GPU: usize = 500;
/// Threads merging staging files into buckets.
const MERGE_THREADS: usize = 2;
/// Compression level of '.bin.zst' buckets.
const ZSTD_LEVEL: i32 = 3;

/*
  Structs
*/
/// File written to '.tmp' and renamed on [commit][AtomicFile::commit].
///
/// A crash during write never leaves a half written bucket.
struct AtomicFile {
    /// Path data is written to.
    tmp_path: PathBuf,
    /// Path it gets renamed to.
    final_path: PathBuf,
    /// 1 MB buffered writer of `tmp_path`.
    writer: BufWriter<File>,
}
impl AtomicFile {
    /// Creates '.tmp' file next to `final_path`.
    ///
    /// # Errors
    ///
    /// If the '.tmp' file can't be created.
    fn new(final_path: impl AsRef<Path>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let final_path = final_path.as_ref().to_path_buf();
        let tmp_path = final_path.with_extension("tmp");
        let writer = BufWriter::with_capacity(1 << 20, File::create(&tmp_path)?);
        Ok(Self {
            tmp_path,
            final_path,
            writer,
        })
    }
    /// Flushes and renames '.tmp' to final path.
    ///
    /// # Errors
    ///
    /// If flush or rename fails.
    fn commit(mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.writer.flush()?;
        std::fs::rename(&self.tmp_path, &self.final_path)?;
        Ok(())
    }
}
impl Write for AtomicFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writer.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

/// Inserts all '.zip' files from `import_dir` to `index`.
///
/// Every processed '.zip' file is removed. When `PRIECO_MAX_STORAGE` (GB) is set
/// and index is bigger, pending files are removed without insertion.
///
/// # Arguments
///
/// * `import_dir` - Directory with '.zip' files.
/// * `index` - Index to insert to.
/// * `writer` - Tantivy writer of `index`.
///
/// # Returns
///
/// A `Result` of the insertion.
///
/// `Ok` when there are no files too.
///
/// # Errors
///
/// * If `import_dir` can't be created or read.
/// * If '.zip' archive or its entry can't be read.
/// * If meta storage insert, Tantivy insert or commit fails.
/// * If [vector_process] fails.
///
/// # Panics
///
/// * If Tantivy schema misses one of the fields.
/// * If meta storage read or major compaction fails.
/// * If `index.vector_path` can't be read.
pub fn run_in(
    import_dir: &str,
    index: &PriecoIndex,
    writer: &Mutex<IndexWriter>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    create_dir_all(import_dir)?;

    // Get files
    let mut files = Vec::with_capacity(100);
    for entry in read_dir(import_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let path = entry.path();
            if let Some(s) = path.to_str()
                && s.contains(".zip")
            {
                files.push(s.to_string());
            }
        }
    }
    if files.is_empty() {
        println!("{}: No files found. Sleeping...", icons::DB_INSERT,);
        return Ok(());
    }

    // Enforce disk limit
    let max_storage_gb: u64 = std::env::var("PRIECO_MAX_STORAGE")
        .unwrap_or_else(|_| "0".to_string())
        .parse()
        .unwrap_or(0);
    if max_storage_gb > 0 {
        let max_storage_bytes: u64 = max_storage_gb * 1024 * 1024 * 1024;

        let tantivy_size = get_dir_size("/app/data/tantivy");
        let meta_size = get_dir_size("/app/data/meta");
        let vector_size = get_dir_size(&index.vector_path);
        let total_size = tantivy_size + meta_size + vector_size;

        if total_size >= max_storage_bytes {
            println!(
                "{} {}: Storage limit reached ({:.2} GB / {} GB). Skipping insertion and discarding pending documents.",
                get_datetime(),
                icons::DB_INSERT,
                total_size as f64 / 1_073_741_824.0,
                max_storage_gb
            );

            // Delete the zip files
            for file_name in &files {
                let _ = remove_file(file_name);
            }
            return Ok(());
        }
    }

    let schema = index.tantivy.schema();
    let doc_id_field = schema.get_field("doc_id").unwrap();
    let domain_id_field = schema.get_field("domain_id").unwrap();
    let title_field = schema.get_field("title").unwrap();
    let description_field = schema.get_field("description").unwrap();
    let content_field = schema.get_field("content").unwrap();
    let keywords_field = schema.get_field("keywords").unwrap();
    let lang_field = schema.get_field("lang").unwrap();
    let loc_field = schema.get_field("loc").unwrap();
    let date_field = schema.get_field("date").unwrap();
    let safe_s_field = schema.get_field("safe_s").unwrap();
    let intent_field = schema.get_field("intent").unwrap();

    // Stemmed fields, missing in indexes made before [crate::tantivy_schema] had them
    let stem_fields = match (
        schema.get_field("title_stem"),
        schema.get_field("content_stem"),
    ) {
        (Ok(title), Ok(content)) => Some((title, content)),
        _ => None,
    };

    let mut compressor = match &*META_DICTIONARY {
        Some(dict) => zstd::bulk::Compressor::with_dictionary(3, dict)?,
        None => zstd::bulk::Compressor::new(3)?,
    };

    // Process files
    let mut vector_idx_buffer: HashMap<u64, Vec<f32>> = HashMap::with_capacity(1_000_000);
    for file_name in &files {
        let zip_file = File::open(file_name)?;
        let mut archive = ZipArchive::new(zip_file)?;

        for entry_idx in 0..archive.len() {
            let entry = archive.by_index(entry_idx)?;
            let entry_name = entry.name()?.to_string();
            if !entry_name.ends_with(".txt") {
                continue;
            }

            let reader = BufReader::with_capacity(1 << 20, entry);
            let mut inserted = 0;

            for line in reader.lines() {
                let line = line?;

                let parts: Vec<&str> = line.split("<-->").collect();

                if parts.len() != 18 {
                    continue;
                }

                let url = sanitize_string(parts[0]);
                let id = url_to_id(&url);

                // Preserve uniqness
                if index.meta_ks.get(id.to_be_bytes()).unwrap().is_some() {
                    continue;
                }

                let vector: Vec<f32> = parts[17]
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if vector.len() != VECTOR_DIM {
                    continue;
                }

                let points: Vec<f32> = parts[11]
                    .replace(['[', ']'], "")
                    .split(", ")
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if points.len() != 4 {
                    continue;
                }

                let doc = WebDocument {
                    url: url.clone(),
                    title: sanitize_string(parts[1]),
                    description: sanitize_string(parts[2]),
                    content: sanitize_string(parts[3]),
                    favicon: sanitize_string(parts[4]),
                    image: sanitize_string(parts[5]),
                    keywords: sanitize_string(parts[6]),
                    safe_s: parts[7] == "true",
                    html: parts[8].to_string(),
                    lang: parts[9].to_string(),
                    loc: parts[10].to_string(),
                    impressions: 0,
                    clicks: 0,
                    confidence: points[0],
                    effort: points[1],
                    qna: points[2],
                    sts: points[3],
                    load: parts[12].parse().unwrap_or_default(),
                    date: parts[13].parse().unwrap_or(0),

                    intent: parts[14].parse().unwrap_or(5),
                    is_mobile: parts[15] == "1" || parts[15] == "true",
                    has_500_words: parts[16] == "1" || parts[16] == "true",

                    search_score: 0.0,
                    source: String::new(),
                };

                /* FJALL */
                let doc_bytes = serde_json::to_vec(&doc)?;
                let compressed_doc = compressor.compress(&doc_bytes)?;
                index.meta_ks.insert(id.to_be_bytes(), &compressed_doc)?;

                /* Tantivy */
                let mut tantivy_doc = tantivy::doc!(
                    doc_id_field => id,
                    domain_id_field => url_to_domain_id(&url),
                    title_field => doc.title.clone(),
                    description_field => doc.description.clone(),
                    content_field => doc.content.clone(),
                    keywords_field => doc.keywords.clone(),
                    lang_field => doc.lang.clone(),
                    loc_field => doc.loc.clone(),
                    date_field => doc.date,
                    safe_s_field => doc.safe_s,
                    intent_field => doc.intent as u64
                );
                if let Some((title, content)) = stem_fields {
                    tantivy_doc.add_text(title, stem_text(&doc.title, &doc.lang));
                    tantivy_doc.add_text(content, stem_text(&doc.content, &doc.lang));
                }
                writer.lock().add_document(tantivy_doc)?;

                if !vector.iter().all(|&val| val == 0.0) {
                    vector_idx_buffer.insert(id, vector);
                }

                inserted += 1;
                if inserted % 1_000 == 0 {
                    let segment_count = index
                        .tantivy
                        .searchable_segment_ids()
                        .map(|segments| segments.len())
                        .unwrap_or(0);

                    println!(
                        "{}: Inserted {} | Tantivy Segments: {}",
                        icons::DB_INSERT,
                        inserted,
                        segment_count
                    );
                }

                if vector_idx_buffer.len() >= MAX_VECTORS_IN_RAM {
                    println!(
                        "{}: Commiting {} vectors",
                        icons::DB_INSERT,
                        vector_idx_buffer.len()
                    );

                    vector_process_retry(&mut vector_idx_buffer, &index.vector_path)?;
                    println!("{}: Vector idx commited", icons::DB_INSERT);
                }
            }

            vector_process_retry(&mut vector_idx_buffer, &index.vector_path)?;
            println!("{}: Vector idx commited", icons::DB_INSERT);
        }

        writer.lock().commit()?;

        drop(archive);
        remove_file(file_name)?;
        println!("{}: Removed {}", icons::DB_INSERT, file_name);
    }

    if !file_exists(SKIP_MERGE_FILE) {
        merge_tantivy(index, writer);

        println!("Compacting Meta...");
        index
            .meta_ks
            .major_compact()
            .expect("Failed to run major compaction");

        println!(
            "{}: Merging staging files into buckets...",
            icons::DB_INSERT
        );

        let staging_files: Vec<usize> = read_dir(&index.vector_path)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name();
                let s = name.to_string_lossy();
                s.strip_prefix("staging_")
                    .and_then(|r| r.strip_suffix(".bin"))
                    .and_then(|id_str| id_str.parse::<usize>().ok())
            })
            .collect();

        let total_buckets = staging_files.len();
        let merged_count = AtomicUsize::new(0);

        let merge_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(MERGE_THREADS)
            .build()?;
        merge_pool.install(|| {
            staging_files.par_iter().for_each(|bucket_id| {
                if let Err(e) = merge_bucket(*bucket_id, &index.vector_path) {
                    println!(
                        "{} Failed to merge bucket {}! {}",
                        get_datetime(),
                        bucket_id,
                        e
                    );
                } else {
                    let current = merged_count.fetch_add(1, Ordering::Relaxed) + 1;

                    if current.is_multiple_of(100) || current == total_buckets {
                        println!(
                            "{}: Merge progress: {}/{} ({:.1}%)",
                            icons::DB_INSERT,
                            current,
                            total_buckets,
                            current as f64 / total_buckets as f64 * 100.0
                        );
                    }
                }
            });
        });

        println!("{}: Merge complete", icons::DB_INSERT);
    }

    Ok(())
}

fn vector_process_retry(
    chunk_buffer: &mut HashMap<u64, Vec<f32>>,
    vector_path: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    loop {
        match vector_process(chunk_buffer, vector_path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                println!(
                    "{} {}: Vector process failed ({}), retry!",
                    get_datetime(),
                    icons::DB_INSERT,
                    e,
                );
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
        }
    }
}

/// Assigns buffered vectors to IVF buckets and appends them to staging files.
///
/// Assigning is done on GPU in batches of [BATCH_SIZE_FOR_GPU].
/// `chunk_buffer` is empty afterwards.
///
/// # Arguments
///
/// * `chunk_buffer` - Map of page id and its vector.
/// * `vector_path` - Directory with vector buckets.
///
/// # Returns
///
/// A `Result` of the processing.
///
/// # Errors
///
/// * If [VECTOR_CENTROPOIDS] fails or returns different number of buckets than vectors.
/// * If [append_to_bucket] fails.
pub fn vector_process(
    chunk_buffer: &mut HashMap<u64, Vec<f32>>,
    vector_path: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let entries: Vec<(u64, Vec<f32>)> = chunk_buffer.drain().collect();
    let mut bucket_data: HashMap<usize, Vec<(u64, Vec<f32>)>> = HashMap::new();

    println!("{}: GPU assigning!", icons::DB_INSERT);
    let mut entries = entries.into_iter();
    loop {
        let batch: Vec<(u64, Vec<f32>)> = entries.by_ref().take(BATCH_SIZE_FOR_GPU).collect();
        if batch.is_empty() {
            break;
        }

        let (ids, vectors): (Vec<u64>, Vec<Vec<f32>>) = batch.into_iter().unzip();
        let bucket_ids = VECTOR_CENTROPOIDS.assign_batch(&vectors)?;
        if bucket_ids.len() != vectors.len() {
            return Err(format!(
                "GPU assigned {} buckets for {} vectors",
                bucket_ids.len(),
                vectors.len()
            )
            .into());
        }

        for ((id, vector), bucket_id) in ids.into_iter().zip(vectors).zip(bucket_ids) {
            bucket_data.entry(bucket_id).or_default().push((id, vector));
        }
    }

    println!(
        "{}: Writing chunks to disk! {}",
        icons::DB_INSERT,
        bucket_data.len()
    );
    for (bucket_id, items) in bucket_data.iter() {
        append_to_bucket(*bucket_id, items, vector_path)
            .map_err(|e| format!("Failed on bucket {}: {}", bucket_id, e))?;
    }

    Ok(())
}

/// Appends records to 'staging_<bucket_id>.bin'.
///
/// Record is id (u64 LE) followed by [VECTOR_DIM] f32 values.
/// File is synced and dropped from page cache.
///
/// # Arguments
///
/// * `bucket_id` - IVF bucket.
/// * `items` - (id, vector) pairs.
/// * `vector_path` - Directory with vector buckets.
///
/// # Returns
///
/// A `Result` of the write.
///
/// # Errors
///
/// If staging file can't be opened, written or synced.
fn append_to_bucket(
    bucket_id: usize,
    items: &[(u64, Vec<f32>)],
    vector_path: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let staging_path = format!("{}/staging_{:06}.bin", vector_path, bucket_id);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&staging_path)?;

    let mut writer = BufWriter::with_capacity(1 << 16, file);
    for (id, vector) in items {
        writer.write_all(&id.to_le_bytes())?;
        let bytes: &[u8] = bytemuck::cast_slice(vector.as_slice());
        writer.write_all(bytes)?;
    }
    let file = writer.into_inner()?;
    file.sync_data()?;
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
    Ok(())
}

/* Merge functions */
/// Commits pending documents and merges all Tantivy segments into one.
///
/// Merge failure is only printed.
///
/// # Arguments
///
/// * `index` - Index to merge.
/// * `writer` - Tantivy writer of `index`.
///
/// # Returns
///
/// None
///
/// # Panics
///
/// If commit fails or segment ids can't be read.
pub fn merge_tantivy(index: &PriecoIndex, writer: &Mutex<IndexWriter>) {
    let mut writer = writer.lock();

    println!("Tantivy Merge: Commiting...");
    writer.commit().expect("Failed to commit pending documents");

    println!("Tantivy Merge: Fetching segments...");
    let segment_ids = index
        .tantivy
        .searchable_segment_ids()
        .expect("Failed to get searchable segment IDs");

    println!(
        "Tantivy Merge: Found {} segments. Merging...",
        segment_ids.len()
    );
    match writer.merge(&segment_ids).wait() {
        Ok(_) => println!("Merge completed successfully!"),
        Err(e) => eprintln!("{} Merge failed: {}", get_datetime(), e),
    }
}

/// Merges 'staging_<bucket_id>.bin' into 'bucket_<bucket_id>.bin.zst'.
///
/// Newer staging records replace old records with the same id,
/// when staging has one id more times, the last one wins.
/// A broken tail of staging file is cut off.
/// Staging file is removed after a successful merge.
///
/// # Arguments
///
/// * `bucket_id` - IVF bucket.
/// * `vector_path` - Directory with vector buckets.
///
/// # Returns
///
/// A `Result` of the merge.
///
/// `Ok` when there is no staging file.
///
/// # Errors
///
/// * If staging or bucket file can't be read or written.
/// * If existing bucket isn't valid zstd.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn merge_bucket(
    bucket_id: usize,
    vector_path: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let staging_path = format!("{}/staging_{:06}.bin", vector_path, bucket_id);
    let zst_path = format!("{}/bucket_{:06}.bin.zst", vector_path, bucket_id);

    if !Path::new(&staging_path).exists() {
        return Ok(());
    }

    let file_size = metadata(&staging_path)?.len() as usize;
    let clean_bytes = (file_size / RECORD_SIZE) * RECORD_SIZE;
    if clean_bytes < file_size {
        let file = OpenOptions::new().write(true).open(&staging_path)?;
        file.set_len(clean_bytes as u64)?;
    }

    let mut staging: HashMap<u64, u64> = HashMap::new();
    {
        let mut f = BufReader::with_capacity(1 << 20, File::open(&staging_path)?);
        let mut id_buf = [0u8; ID_SIZE];
        let mut current_offset = 0u64;
        let skip_bytes = (VECTOR_DIM * 4) as i64;

        while f.read_exact(&mut id_buf).is_ok() {
            let id = u64::from_le_bytes(id_buf);
            staging.insert(id, current_offset);
            f.seek(SeekFrom::Current(skip_bytes))?;
            current_offset += RECORD_SIZE as u64;
        }
    }

    let out = AtomicFile::new(&zst_path)?;
    let mut encoder = ZstdEncoder::new(out, ZSTD_LEVEL)?;

    if Path::new(&zst_path).exists() {
        let zst_file = File::open(&zst_path)?;
        let mut decoder = match zstd::stream::Decoder::new(zst_file) {
            Ok(dec) => dec,
            Err(e) => {
                println!(
                    "{} {}: Bucket {} zst corrupted ({e}), rebuilding from staging only",
                    get_datetime(),
                    icons::DB_INSERT,
                    bucket_id
                );
                return Err(e.into());
            }
        };

        let mut record_buf = vec![0u8; RECORD_SIZE];

        while decoder.read_exact(&mut record_buf).is_ok() {
            let id = u64::from_le_bytes(record_buf[0..ID_SIZE].try_into().unwrap());

            if !staging.contains_key(&id) {
                encoder.write_all(&record_buf)?;
            }
        }
    }

    {
        let mut f = BufReader::with_capacity(1 << 20, File::open(&staging_path)?);
        let mut record_buf = vec![0u8; RECORD_SIZE];
        let mut current_offset = 0u64;

        while f.read_exact(&mut record_buf).is_ok() {
            let id = u64::from_le_bytes(record_buf[0..ID_SIZE].try_into().unwrap());

            if staging.get(&id) == Some(&current_offset) {
                encoder.write_all(&record_buf)?;
            }

            current_offset += RECORD_SIZE as u64;
        }
    }

    let atomic = encoder.finish()?;
    atomic.commit()?;
    remove_file(&staging_path)?;

    Ok(())
}

/* Helper functions */
/// Removes `"` and `'` from text.
fn sanitize_string(s: &str) -> String {
    s.replace(['"', '\''], "")
}

/* Insert Decentralized results */
/// Writes documents received from other nodes as a '.zip' file to [INSERTER_IMPORT_DIR].
///
/// The next inserter run inserts them. Vectors are zero, so pages go only to meta storage and Tantivy.
/// Errors are ignored.
///
/// # Arguments
///
/// * `docs` - Documents from a peer.
///
/// # Returns
///
/// None
pub async fn ingest_peer_documents(docs: Vec<WebDocument>) {
    tokio::task::spawn_blocking(move || {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();

        let file_path = format!(
            "{}/peer_import_{}.zip",
            crate::INSERTER_IMPORT_DIR,
            timestamp
        );

        let file = match File::create(&file_path) {
            Ok(f) => f,
            Err(_) => return,
        };

        let mut zip = ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

        if zip
            .start_file(format!("peer_{}.txt", timestamp), options)
            .is_err()
        {
            return;
        }

        let vector = vec!["0.0"; VECTOR_DIM].join(" ");

        for doc in docs {
            let points = format!(
                "[{}, {}, {}, {}]",
                doc.confidence, doc.effort, doc.qna, doc.sts
            );

            let line = format!(
                "{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}<-->{}\n",
                doc.url,
                doc.title,
                doc.description,
                doc.content,
                doc.favicon,
                doc.image,
                doc.keywords,
                doc.safe_s,
                doc.html,
                doc.lang,
                doc.loc,
                points,
                doc.load,
                doc.date,
                doc.intent,
                doc.is_mobile,
                doc.has_500_words,
                vector
            );

            let _ = zip.write_all(line.as_bytes());
        }

        let _ = zip.finish();
    });
}
