//! # Reindex (temporary)
//!
//! Builds a new Tantivy index from meta storage, with [tantivy_schema].
//! Stemmed fields are filled with [stem_text] in the page's language.
//!
//! ## Architecture
//!
//! 1. [**Trigger**:][REINDEX_FILE] PriEco starts [run] when the file exists.
//! 2. [**Read**:][run] Whole meta storage sequentially, documents decoded in parallel.
//! 3. [**Insert**:][run] Into the new index, committed every [COMMIT_EVERY] documents.
//! 4. [**Merge**:][run] Into [MERGE_SEGMENTS] segments, in groups of [MERGE_GROUP],
//!    [MERGE_PARALLEL] groups at a time.
//!    An existing complete index is only merged, so a restart continues the merge.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-04
//! * Last Modified: 2027-01-01
//!
//! ## Planned Improvements
//!
//! - [ ] Remove after the swap

/*
  Import system libraries
*/
use std::{
    error::Error,
    fs::{create_dir_all, read_dir},
    io::Read,
    path::Path,
    time::Instant,
};

/*
  Import external libraries
*/
use fjall::Keyspace;
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use tantivy::{
    Index, IndexWriter, TantivyDocument, index::SegmentId, indexer::NoMergePolicy,
    tokenizer::TextAnalyzer,
};

/*
  Import own libraries
*/
use prieco_core_base::{WebDocument, get_datetime, icons, url_to_domain_id};
use prieco_core_index::{Multilingual, stem_text, tantivy_schema};
use prieco_core_meta::META_DECODER;

/*
  Constants
*/
/// Starts [run] on PriEco start when it exists, removed after success.
pub const REINDEX_FILE: &str = "runtime/reindex.txt";
/// Tantivy writer threads.
const WRITER_THREADS: usize = 2;
/// Tantivy writer heap, all threads together.
const WRITER_HEAP: usize = 1_000_000_000;
/// Meta entries decoded at once.
const BATCH: usize = 20_000;
/// Documents between commits.
const COMMIT_EVERY: usize = 1_000_000;
/// Most segments merged at once, more read too many files at once and thrash the page cache.
const MERGE_GROUP: usize = 40;
/// Segments left after the merge, one per Tantivy search thread.
const MERGE_SEGMENTS: usize = 6;
/// Groups merged at the same time, below the writer's 4 merge threads to leave CPU for search.
const MERGE_PARALLEL: usize = 3;

/// Builds a new Tantivy index in `out_dir` from `meta_ks`, merged into [MERGE_SEGMENTS] segments.
///
/// Meta is read from a snapshot, pages inserted after the start are missing in the new index.
/// When `out_dir` already has an index, it's only merged, it must hold every page.
///
/// # Arguments
///
/// * `meta_ks` - Meta storage to read.
/// * `out_dir` - New index directory, created if missing, empty or with a complete index.
/// * `stop` - Checked between batches and merges, stops when true, finished merges are kept.
///
/// # Returns
///
/// A `Result` of the reindex.
///
/// # Errors
///
/// * If `out_dir` has files but no index, or can't be created.
/// * If no document can be decoded.
/// * If Tantivy insert, commit or merge fails.
/// * If `stop` returned true.
pub fn run(
    meta_ks: &Keyspace,
    out_dir: &str,
    stop: impl Fn() -> bool,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    create_dir_all(out_dir)?;
    let existing = Path::new(out_dir).join("meta.json").exists();
    if !existing && read_dir(out_dir)?.next().is_some() {
        return Err(format!("{} is not empty", out_dir).into());
    }

    let index = if existing {
        Index::open_in_dir(out_dir)?
    } else {
        Index::create_in_dir(out_dir, tantivy_schema())?
    };
    index
        .tokenizers()
        .register("multilingual", TextAnalyzer::from(Multilingual::new()));

    let schema = index.schema();
    let doc_id_field = schema.get_field("doc_id")?;
    let domain_id_field = schema.get_field("domain_id")?;
    let title_field = schema.get_field("title")?;
    let description_field = schema.get_field("description")?;
    let content_field = schema.get_field("content")?;
    let keywords_field = schema.get_field("keywords")?;
    let lang_field = schema.get_field("lang")?;
    let loc_field = schema.get_field("loc")?;
    let date_field = schema.get_field("date")?;
    let safe_s_field = schema.get_field("safe_s")?;
    let intent_field = schema.get_field("intent")?;
    let title_stem_field = schema.get_field("title_stem")?;
    let content_stem_field = schema.get_field("content_stem")?;

    let mut writer: IndexWriter = index.writer_with_num_threads(WRITER_THREADS, WRITER_HEAP)?;
    writer.set_merge_policy(Box::new(NoMergePolicy));

    // Insert
    // Skipped for an existing index, its pages are already committed
    let start = Instant::now();
    let mut added = 0usize;
    let mut failed = 0usize;
    if existing {
        println!(
            "{}: Reindex found {} docs in {}, merging only",
            icons::DB_INSERT,
            index.reader()?.searcher().num_docs(),
            out_dir
        );
    } else {
        println!("{}: Reindex to {} started", icons::DB_INSERT, out_dir);
        let mut since_commit = 0usize;
        let mut batch: Vec<(u64, Vec<u8>)> = Vec::with_capacity(BATCH);
        let mut iter = meta_ks.iter();

        loop {
            if stop() {
                return Err("stopped".into());
            }

            batch.clear();
            for guard in iter.by_ref() {
                match guard.into_inner() {
                    Ok((key, value)) if key.len() == 8 => {
                        let id = u64::from_be_bytes(key.as_ref().try_into()?);
                        batch.push((id, value.to_vec()));
                    }
                    Ok(_) => failed += 1,
                    Err(e) => {
                        println!(
                            "{} {}: Reindex meta read error: {}",
                            get_datetime(),
                            icons::DB_INSERT,
                            e
                        );
                        failed += 1;
                    }
                }
                if batch.len() == BATCH {
                    break;
                }
            }
            if batch.is_empty() {
                break;
            }

            let docs: Vec<Option<TantivyDocument>> = std::mem::take(&mut batch)
                .into_par_iter()
                .map(|(id, value)| {
                    let doc = decode(&value)?;
                    Some(tantivy::doc!(
                        doc_id_field => id,
                        domain_id_field => url_to_domain_id(&doc.url),
                        title_stem_field => stem_text(&doc.title, &doc.lang),
                        content_stem_field => stem_text(&doc.content, &doc.lang),
                        title_field => doc.title,
                        description_field => doc.description,
                        content_field => doc.content,
                        keywords_field => doc.keywords,
                        lang_field => doc.lang,
                        loc_field => doc.loc,
                        date_field => doc.date,
                        safe_s_field => doc.safe_s,
                        intent_field => doc.intent as u64
                    ))
                })
                .collect();

            for doc in docs {
                match doc {
                    Some(doc) => {
                        writer.add_document(doc)?;
                        added += 1;
                        since_commit += 1;
                    }
                    None => failed += 1,
                }
            }
            if added == 0 && failed > 0 {
                return Err("no document could be decoded".into());
            }

            if since_commit >= COMMIT_EVERY {
                writer.commit()?;
                since_commit = 0;
            }
            println!(
                "{}: Reindexed {} | failed {} | {:.0} docs/s",
                icons::DB_INSERT,
                added,
                failed,
                added as f64 / start.elapsed().as_secs_f64()
            );
        }

        writer.commit()?;
    }
    writer.garbage_collect_files().wait()?;

    // Merge
    // Rounds of groups of at most MERGE_GROUP segments of similar size, until MERGE_SEGMENTS are left
    let mut metas = index.searchable_segment_metas()?;
    metas.sort_by_key(|meta| meta.num_docs());
    let mut segment_ids: Vec<SegmentId> = metas.iter().map(|meta| meta.id()).collect();
    drop(metas);
    println!(
        "{}: Reindex merging {} segments into {}...",
        icons::DB_INSERT,
        segment_ids.len(),
        MERGE_SEGMENTS
    );
    while segment_ids.len() > MERGE_SEGMENTS {
        let group = segment_ids
            .len()
            .div_ceil(MERGE_SEGMENTS)
            .clamp(2, MERGE_GROUP);
        let chunks: Vec<&[SegmentId]> = segment_ids
            .chunks(group)
            .filter(|chunk| chunk.len() > 1)
            .collect();
        let mut merged = 0usize;
        for batch in chunks.chunks(MERGE_PARALLEL) {
            if stop() {
                return Err("stopped".into());
            }

            let merges: Vec<_> = batch.iter().map(|chunk| writer.merge(chunk)).collect();
            for merge in merges {
                merge.wait()?;
            }
            merged += batch.len();
            println!(
                "{}: Reindex merged group {}/{} of {} segments, {:.0}s",
                icons::DB_INSERT,
                merged,
                chunks.len(),
                group,
                start.elapsed().as_secs_f64()
            );
        }
        writer.garbage_collect_files().wait()?;
        let mut metas = index.searchable_segment_metas()?;
        metas.sort_by_key(|meta| meta.num_docs());
        segment_ids = metas.iter().map(|meta| meta.id()).collect();
    }
    writer.garbage_collect_files().wait()?;
    writer.wait_merging_threads()?;

    let searcher = index.reader()?.searcher();
    println!(
        "{}: Reindex done in {:.0}s: {} added, {} failed, {} docs, {} segments",
        icons::DB_INSERT,
        start.elapsed().as_secs_f64(),
        added,
        failed,
        searcher.num_docs(),
        searcher.segment_readers().len(),
    );
    Ok(())
}

/// Decompresses and parses one meta entry.
fn decode(value: &[u8]) -> Option<WebDocument> {
    let mut buf = Vec::new();
    match META_DECODER.as_ref() {
        Some(dict) => {
            zstd::stream::Decoder::with_prepared_dictionary(value, dict)
                .ok()?
                .read_to_end(&mut buf)
                .ok()?;
        }
        None => {
            zstd::stream::Decoder::new(value)
                .ok()?
                .read_to_end(&mut buf)
                .ok()?;
        }
    }
    serde_json::from_slice(&buf).ok()
}
