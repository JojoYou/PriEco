//! # Index Updater
//!
//! Applies [Update] rules to pages already in the index, for example removing dead links.
//!
//! ## Architecture
//!
//! 1. [**Ceiling**:][UpdateEngine::run] A new update gets the current max page id as its ceiling.
//!     * Pages inserted later already follow the rule.
//! 2. [**Cursor**:][UpdateEngine::run] The unfinished update with the furthest progress drives the scan.
//!     * Other updates are applied on the same pages, so meta storage is read once.
//!     * Ranges already processed are skipped.
//! 3. [**Apply**:][Update::apply] Every page is decoded and passed to all updates.
//! 4. [**Flush**:][UpdateEngine::flush_batch] Every 1000 scanned pages.
//!     * Modified pages are rewritten in meta storage and Tantivy.
//!     * Deleted pages are removed from meta storage, blob storage and Tantivy.
//! 5. [**State**:][UpdateState] Finished ranges are saved to [INDEX_UPDATES_FILE], so updating continues after restart.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-09-16
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

use std::{
    collections::HashMap,
    fs::{read_to_string, write},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use ahash::RandomState;
use serde::{Deserialize, Serialize};

use prieco_core_base::{
    INDEX_UPDATES_FILE, SEARCHED_K1, SEARCHED_K2, WebDocument, get_datetime, icons,
    url_to_domain_id,
};
use prieco_core_index::{TANTIVY_INDEX, TANTIVY_WRITER, stem_text};
use prieco_core_meta::{META_DECODER, META_DICTIONARY, PRIECO_BLOBS, PRIECO_META};
use tantivy::Term;

// State
/// Inclusive range of page ids.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Range {
    /// First id.
    pub start: u64,
    /// Last id.
    pub end: u64,
}

/// Progress of all updates, saved as JSON.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct UpdateState {
    /// Update id → processed ranges, sorted and merged.
    pub finished_ranges: HashMap<String, Vec<Range>>,
    /// Update id → max page id the update has to reach.
    pub absolute_ceilings: HashMap<String, u64>,
}

impl UpdateState {
    /// Loads state from JSON file.
    ///
    /// Missing or broken file gives an empty state.
    pub fn load(path: &Path) -> Self {
        read_to_string(path)
            .ok()
            .and_then(|data| serde_json::from_str(&data).ok())
            .unwrap_or_default()
    }

    /// Saves state as pretty JSON. Errors are ignored.
    pub fn save(&self, path: &Path) {
        if let Ok(data) = serde_json::to_string_pretty(self) {
            let _ = write(path, data);
        }
    }

    /// Marks `start..=end` as processed for update `id`.
    ///
    /// Overlapping and touching ranges are merged into one.
    pub fn add(&mut self, id: &str, start: u64, end: u64) {
        let ranges = self.finished_ranges.entry(id.to_string()).or_default();
        ranges.push(Range { start, end });
        ranges.sort_by_key(|r| r.start);

        let mut merged: Vec<Range> = Vec::new();
        for current in ranges.drain(..) {
            if let Some(last) = merged.last_mut()
                && current.start <= last.end.saturating_add(1)
            {
                last.end = last.end.max(current.end);
                continue;
            }
            merged.push(current);
        }

        *ranges = merged;
    }

    /// True if `doc_id` is in a processed range of update `id`.
    pub fn processed(&self, id: &str, doc_id: u64) -> bool {
        self.finished_ranges
            .get(id)
            .is_some_and(|ranges| ranges.iter().any(|r| doc_id >= r.start && doc_id <= r.end))
    }

    /// True if update `id` processed everything from 0 to its ceiling.
    ///
    /// False when the update has no ceiling yet.
    pub fn finished(&self, id: &str) -> bool {
        let target = match self.absolute_ceilings.get(id) {
            Some(&t) => t,
            None => return false,
        };

        if let Some(ranges) = self.finished_ranges.get(id)
            && let Some(first_range) = ranges.first()
        {
            return first_range.start == 0 && first_range.end >= target;
        }
        false
    }

    /// First id after the range starting at 0.
    ///
    /// 0 when nothing from the start was processed.
    pub fn unprocessed_id(&self, update_id: &str) -> u64 {
        if let Some(ranges) = self.finished_ranges.get(update_id)
            && let Some(first_range) = ranges.first()
            && first_range.start == 0
        {
            return first_range.end.saturating_add(1);
        }

        0
    }

    /// End of the processed range of update `id` that contains `doc_id`.
    pub fn processed_range_end(&self, id: &str, doc_id: u64) -> Option<u64> {
        self.finished_ranges.get(id).and_then(|ranges| {
            for r in ranges {
                if doc_id >= r.start && doc_id <= r.end {
                    return Some(r.end);
                }
            }
            None
        })
    }
}

// Engine
/// Result of [Update::apply] on one page.
pub enum UpdateAction {
    /// Page stays as it is.
    Unchanged,
    /// Page was changed and gets saved.
    Modified,
    /// Page gets removed from the index.
    Deleted,
}

/// Rule applied to every page in the index.
pub trait Update: Send + Sync {
    /// Unique id, the progress is saved under it.
    ///
    /// Changing it runs the update again from the start.
    fn id(&self) -> &'static str;
    /// Applies the rule on `doc`, may change it.
    fn apply(&self, doc: &mut WebDocument) -> UpdateAction;
}

/// Runs registered updates over the index.
pub struct UpdateEngine {
    /// Registered updates.
    updates: Vec<Box<dyn Update>>,
    /// [UpdateState] file, [INDEX_UPDATES_FILE].
    state_file: PathBuf,
}

impl UpdateEngine {
    /// Engine with no updates.
    pub fn new() -> Self {
        Self {
            updates: Vec::new(),
            state_file: PathBuf::from(INDEX_UPDATES_FILE),
        }
    }

    /// Registers an update.
    pub fn add(&mut self, update: Box<dyn Update>) {
        self.updates.push(update);
    }

    /// Runs updates until the driving update reaches its ceiling.
    ///
    /// Does nothing when there are no updates or all are finished.
    /// Progress is saved every 1000 pages.
    ///
    /// # Arguments
    ///
    /// None
    ///
    /// # Returns
    ///
    /// None
    ///
    /// # Panics
    ///
    /// If a meta storage key is shorter than 8 bytes.
    pub fn run(&self) {
        // No updates to process
        if self.updates.is_empty() {
            return;
        }

        // Load states of updates
        let mut state = UpdateState::load(&self.state_file);
        let meta_ks = &PRIECO_META.meta_ks;

        // Get maximum id the updater needs to update to
        // Prevents newly inserted items from being updated
        // as they already follow the new rule
        let current_max_db_id = meta_ks
            .iter()
            .next_back()
            .and_then(|guard| guard.into_inner().ok())
            .map(|(k, _)| u64::from_be_bytes(k[0..8].try_into().unwrap()))
            .unwrap_or(0);
        println!(
            "{}: Found max DB ID: {}",
            icons::INDEX_UPDATER,
            current_max_db_id
        );
        let mut state_changed = false;
        for update in &self.updates {
            if !state.absolute_ceilings.contains_key(update.id()) {
                state
                    .absolute_ceilings
                    .insert(update.id().to_string(), current_max_db_id);
                state_changed = true;
            }
        }
        if state_changed {
            state.save(&self.state_file);
        }

        // Select the oldest unfinished updater to take the cursor
        // Only the oldest unfinished updater has the cursor
        // While this one runs the other apply their filters on items too
        // Saving disk I/O
        // As oldest hasn't updated certain items, the newer updaters haven't updated them too
        let driving_update = match self
            .updates
            .iter()
            .filter(|u| !state.finished(u.id()))
            .max_by_key(|u| state.unprocessed_id(u.id()))
        {
            Some(u) => u,
            None => {
                println!("{}: No pending updates found.", icons::INDEX_UPDATER);
                return;
            }
        };

        // Max item the updater is allowed to update
        // Newer items than the updater already follow new rules
        // thus don't need to be updated
        let absolute_ceiling_item = *state.absolute_ceilings.get(driving_update.id()).unwrap();

        // Next item the updater must update
        let mut current_item = state.unprocessed_id(driving_update.id());
        println!(
            "{}: Starting cursor at {} with target ceiling {}",
            icons::INDEX_UPDATER,
            current_item,
            absolute_ceiling_item
        );

        // Process from next item [current_item] to [absolute_ceiling_item]
        let mut batch_modified = Vec::with_capacity(1_000);
        let mut batch_deleted: Vec<(u64, String)> = Vec::with_capacity(1_000);
        let mut batch_start_id = current_item;
        let mut items_scanned = 0;
        'scan: while current_item <= absolute_ceiling_item {
            // If current id is in already processed range, skip the range
            if let Some(range_end) = state.processed_range_end(driving_update.id(), current_item) {
                current_item = range_end.saturating_add(1);
                batch_start_id = current_item;
                if range_end >= absolute_ceiling_item {
                    break;
                }
                continue;
            }

            // Get items
            let iter = meta_ks.range(current_item.to_be_bytes()..);
            for guard in iter {
                let (key, value) = match guard.into_inner() {
                    Ok(kv) => kv,
                    Err(e) => {
                        println!(
                            "{} {}: Failed to read DB key/value! Error: {}",
                            get_datetime(),
                            icons::INDEX_UPDATER,
                            e
                        );

                        continue;
                    }
                };
                let doc_id = u64::from_be_bytes(key[0..8].try_into().unwrap());

                if doc_id > absolute_ceiling_item {
                    break 'scan;
                }

                // In front of us may be a range already processed by older updater
                if state
                    .processed_range_end(driving_update.id(), doc_id)
                    .is_some()
                {
                    if !batch_modified.is_empty() || !batch_deleted.is_empty() {
                        self.flush_batch(&batch_modified, &batch_deleted);
                        batch_modified.clear();
                        batch_deleted.clear();
                    }

                    if doc_id > batch_start_id {
                        self.update_state(&mut state, batch_start_id, doc_id - 1);
                    }

                    items_scanned = 0;
                    current_item = doc_id;
                    continue 'scan;
                }

                items_scanned += 1;

                // Decode item and serialize it to [WebDocument]
                let decoded_result = if let Some(dict) = META_DECODER.as_ref() {
                    zstd::stream::Decoder::with_prepared_dictionary(value.as_ref(), dict).and_then(
                        |mut decoder| {
                            let mut buf = Vec::new();
                            decoder.read_to_end(&mut buf)?;
                            Ok(buf)
                        },
                    )
                } else {
                    zstd::decode_all(value.as_ref())
                };

                let mut final_document: Option<WebDocument> = None;
                match decoded_result {
                    Ok(decompressed) => {
                        match serde_json::from_slice::<WebDocument>(&decompressed) {
                            Ok(d) => final_document = Some(d),
                            Err(e) => {
                                println!(
                                    "{} {}: JSON decode failed for doc_id {}: {}",
                                    get_datetime(),
                                    icons::INDEX_UPDATER,
                                    doc_id,
                                    e
                                );
                            }
                        }
                    }
                    Err(e) => {
                        println!(
                            "{} {}: ZSTD decode failed for doc_id {}: {}",
                            get_datetime(),
                            icons::INDEX_UPDATER,
                            doc_id,
                            e
                        );
                    }
                }

                if let Some(mut document) = final_document {
                    // Check update viability
                    let mut save_to_disk = false; // Update changed the item
                    let mut tombstoned = false; // Mark for deletion
                    for update in &self.updates {
                        let update_max_ceiling: u64 = state
                            .absolute_ceilings
                            .get(update.id())
                            .copied()
                            .unwrap_or(0);
                        let processed_item: bool = state.processed(update.id(), doc_id);

                        // Apply updates
                        if !processed_item && doc_id <= update_max_ceiling {
                            match update.apply(&mut document) {
                                UpdateAction::Modified => save_to_disk = true,
                                UpdateAction::Deleted => {
                                    tombstoned = true;
                                    break;
                                }
                                UpdateAction::Unchanged => {}
                            }
                        }
                    }

                    if tombstoned {
                        batch_deleted.push((doc_id, document.url.clone()));
                    } else if save_to_disk {
                        batch_modified.push((doc_id, document));
                    }
                }

                if items_scanned >= 1000 {
                    if !batch_modified.is_empty() || !batch_deleted.is_empty() {
                        self.flush_batch(&batch_modified, &batch_deleted);
                        batch_modified.clear();
                        batch_deleted.clear();
                    }
                    self.update_state(&mut state, batch_start_id, doc_id);
                    batch_start_id = doc_id.saturating_add(1);
                    items_scanned = 0;
                }
            }

            break;
        }

        if !batch_modified.is_empty() || !batch_deleted.is_empty() {
            self.flush_batch(&batch_modified, &batch_deleted);
        }
        if batch_start_id <= absolute_ceiling_item {
            self.update_state(&mut state, batch_start_id, absolute_ceiling_item);
        }
    }

    /// Marks `start..=end` as processed for all updates and saves state.
    fn update_state(&self, state: &mut UpdateState, start: u64, end: u64) {
        for update in &self.updates {
            state.add(update.id(), start, end);
        }
        state.save(&self.state_file);
    }

    /// Writes modified pages and removes deleted ones.
    ///
    /// Modified pages are recompressed, saved to meta storage and reindexed in Tantivy.
    /// Deleted pages are removed from meta, blob storage and Tantivy.
    /// Changes in Tantivy are visible after the next commit.
    ///
    /// # Panics
    ///
    /// If Tantivy schema misses one of the fields or compression fails.
    fn flush_batch(&self, modified: &[(u64, WebDocument)], deleted: &[(u64, String)]) {
        let schema = TANTIVY_INDEX.schema();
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

        // Stemmed fields
        let stem_fields = match (
            schema.get_field("title_stem"),
            schema.get_field("content_stem"),
        ) {
            (Ok(title), Ok(content)) => Some((title, content)),
            _ => None,
        };

        let tantivy_writer = TANTIVY_WRITER.lock();

        // Update
        for (id, doc) in modified {
            let doc_bytes = serde_json::to_vec(doc).unwrap();
            let compressed = if let Some(dict_bytes) = META_DICTIONARY.as_ref() {
                let mut encoder =
                    zstd::stream::Encoder::with_dictionary(Vec::new(), 3, dict_bytes).unwrap();
                encoder.write_all(&doc_bytes).unwrap();
                encoder.finish().unwrap()
            } else {
                zstd::encode_all(doc_bytes.as_slice(), 3).unwrap()
            };

            // Meta
            let _ = PRIECO_META.meta_ks.insert(id.to_be_bytes(), &compressed);

            // Tantivy
            tantivy_writer.delete_term(Term::from_field_u64(doc_id_field, *id));
            let mut tantivy_doc = tantivy::doc!(
                doc_id_field => *id,
                domain_id_field => url_to_domain_id(&doc.url),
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

            let _ = tantivy_writer.add_document(tantivy_doc);
        }

        for (id, url) in deleted {
            let meta_key = id.to_be_bytes();
            let _ = PRIECO_META.meta_ks.remove(meta_key);

            let build_hasher = RandomState::with_seeds(SEARCHED_K1, SEARCHED_K2, 0, 0);

            let blob_id: u64 = build_hasher.hash_one(url);

            let blob_key = blob_id.to_le_bytes();
            let _ = PRIECO_BLOBS.blobs_ks.remove(blob_key);

            tantivy_writer.delete_term(Term::from_field_u64(doc_id_field, *id));
        }
    }
}

impl Default for UpdateEngine {
    fn default() -> Self {
        Self::new()
    }
}
