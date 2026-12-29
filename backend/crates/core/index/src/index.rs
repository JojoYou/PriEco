//! # Index
//!
//! [PRIECO_INDEX] = Tantivy ([TANTIVY_INDEX]) + meta + IVF vectors.
//! [next_tantivy_schema] adds stemmed fields, filled with [stem_text].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-29

/*
  Import system libraries
*/
use std::fs::create_dir_all;
use std::path::Path;
use std::sync::Arc;

/*
  Import external libraries
*/
use charabia::{Tokenizer as CHARABIA_TOKENIZER, TokenizerBuilder};
use fjall::{Database as FJALL_DATABASE, Keyspace};
use frostem::Stemmer;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tantivy::directory::MmapDirectory;
use tantivy::query::QueryParser;
use tantivy::schema::{
    FAST, INDEXED, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions,
};
use tantivy::tokenizer::{TextAnalyzer, Token, TokenStream, Tokenizer as TANTIVY_TOKENIZER};
use tantivy::{Executor, Index, IndexReader, IndexWriter, ReloadPolicy};

/*
  Import own libraries
*/
use prieco_core_base::PRIECO_CONFIG;
use prieco_core_base::work::WorkMeter;
use prieco_core_meta::PRIECO_META;
use prieco_core_meta::meta::{load_meta_db, load_meta_ks};

/*
  Index
*/
/// Memory of Tantivy writer, in bytes.
pub const TANTIVY_HEAP_SIZE: usize = 512_000_000;
/// Threads of Tantivy writer.
pub const TANTIVY_WRITER_THREADS: usize = 2;
/// Tantivy index of this node.
pub static TANTIVY_INDEX: Lazy<Arc<Index>> =
    Lazy::new(|| Arc::new(load_tantivy(&PRIECO_CONFIG.tantivy_path, tantivy_schema())));

/// Schema of [TANTIVY_INDEX].
fn tantivy_schema() -> Schema {
    let mut builder = Schema::builder();

    builder.add_u64_field("doc_id", STORED | INDEXED);
    builder.add_u64_field("domain_id", INDEXED | FAST);

    let multilingual = TextFieldIndexing::default()
        .set_tokenizer("multilingual")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let text_opts = TextOptions::default().set_indexing_options(multilingual);

    builder.add_text_field("title", text_opts.clone());
    builder.add_text_field("description", text_opts.clone());
    builder.add_text_field("content", text_opts.clone());
    builder.add_text_field("keywords", text_opts);

    builder.add_text_field("lang", STRING | FAST);
    builder.add_text_field("loc", STRING | FAST);
    builder.add_i64_field("date", INDEXED | FAST);
    builder.add_bool_field("safe_s", INDEXED | FAST);

    builder.add_u64_field("intent", INDEXED | FAST);

    builder.build()
}

/// Schema being tried, used by [PriecoIndex::open] (benchmark) and the reindex.
///
/// Becomes [tantivy_schema] after the official index is reindexed with it.
/// Adds fast `doc_id` and `title_stem`, `content_stem`,
/// text of [stem_text] with frequencies only, no positions.
pub fn next_tantivy_schema() -> Schema {
    let mut builder = Schema::builder();

    builder.add_u64_field("doc_id", STORED | INDEXED | FAST);
    builder.add_u64_field("domain_id", INDEXED | FAST);

    let multilingual = TextFieldIndexing::default()
        .set_tokenizer("multilingual")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let text_opts = TextOptions::default().set_indexing_options(multilingual);

    builder.add_text_field("title", text_opts.clone());
    builder.add_text_field("description", text_opts.clone());
    builder.add_text_field("content", text_opts.clone());
    builder.add_text_field("keywords", text_opts);

    // Stemmed text
    let stemmed = TextFieldIndexing::default()
        .set_tokenizer("multilingual")
        .set_index_option(IndexRecordOption::WithFreqs);
    let stem_opts = TextOptions::default().set_indexing_options(stemmed);

    builder.add_text_field("title_stem", stem_opts.clone());
    builder.add_text_field("content_stem", stem_opts);

    builder.add_text_field("lang", STRING | FAST);
    builder.add_text_field("loc", STRING | FAST);
    builder.add_i64_field("date", INDEXED | FAST);
    builder.add_bool_field("safe_s", INDEXED | FAST);

    builder.add_u64_field("intent", INDEXED | FAST);

    builder.build()
}

/// Opens or creates a Tantivy index.
///
/// # Arguments
///
/// * `path` - Directory of the index. Must exist.
/// * `schema` - [tantivy_schema] or [next_tantivy_schema], must match an existing index.
///
/// # Returns
///
/// Index with the multilingual tokenizer registered.
///
/// # Panics
///
/// If the directory can't be opened, the index is corrupted or has another schema. Start-up only.
fn load_tantivy(path: &str, schema: Schema) -> Index {
    // Open index
    let dir = MmapDirectory::open(Path::new(path)).expect("Failed to open Tantivy V2 directory");
    let mut index =
        Index::open_or_create(dir, schema.clone()).expect("Failed to open Tantivy index");
    index
        .set_multithread_executor(6)
        .expect("Failed to set Tantivy executor");

    index
        .tokenizers()
        .register("multilingual", TextAnalyzer::from(Multilingual::new()));

    index
}

/// Reader of [TANTIVY_INDEX].
pub static TANTIVY_READER: Lazy<Arc<IndexReader>> =
    Lazy::new(|| Arc::new(load_tantivy_reader(&TANTIVY_INDEX)));

/// Creates a reader that reloads shortly after every commit.
///
/// # Arguments
///
/// * `index` - Index to read.
///
/// # Returns
///
/// Reader of the index.
///
/// # Panics
///
/// If Tantivy can't create the reader. Start-up only.
fn load_tantivy_reader(index: &Index) -> IndexReader {
    index
        .reader_builder()
        .reload_policy(ReloadPolicy::OnCommitWithDelay)
        .doc_store_cache_num_blocks(10_000)
        .try_into()
        .expect("Failed to create Tantivy reader")
}

/// The only writer of [TANTIVY_INDEX].
pub static TANTIVY_WRITER: Lazy<Arc<Mutex<IndexWriter>>> = Lazy::new(|| {
    Arc::new(Mutex::new(
        TANTIVY_INDEX
            .writer_with_num_threads(TANTIVY_WRITER_THREADS, TANTIVY_HEAP_SIZE)
            .expect("Failed to create Tantivy V2 writer"),
    ))
});

/// Query parser of [TANTIVY_INDEX].
pub static TANTIVY_QUERY_PARSER: Lazy<QueryParser> =
    Lazy::new(|| load_query_parser(&TANTIVY_INDEX));

/// Creates the query parser over title, description, content and keywords.
///
/// All terms must match by default.
///
/// # Arguments
///
/// * `index` - Index the parser is for.
///
/// # Returns
///
/// Query parser of the index.
///
/// # Panics
///
/// If the index has no PriEco schema. Start-up only.
fn load_query_parser(index: &Index) -> QueryParser {
    let schema = index.schema();
    let title_field = schema.get_field("title").unwrap();
    let description_field = schema.get_field("description").unwrap();
    let content_field = schema.get_field("content").unwrap();
    let keywords_field = schema.get_field("keywords").unwrap();

    let mut parser = QueryParser::for_index(
        index,
        vec![
            title_field,
            description_field,
            content_field,
            keywords_field,
        ],
    );

    parser.set_field_boost(title_field, 1.5);
    parser.set_field_boost(keywords_field, 2.0);
    parser.set_field_boost(description_field, 0.5);

    // parser.set_conjunction_by_default();// AND

    parser
}

/// One searchable index: Tantivy, result meta data and vector buckets.
///
/// Search and the inserter take it as an argument, so they can run
/// on the official index ([PRIECO_INDEX]) or on a benchmark index.
pub struct PriecoIndex {
    /// Tantivy index.
    pub tantivy: Arc<Index>,
    /// Reader of `tantivy`.
    pub reader: Arc<IndexReader>,
    /// Query parser of `tantivy`.
    pub query_parser: QueryParser,

    /// Meta database.
    pub meta_db: FJALL_DATABASE,
    /// Page id → zstd [WebDocument][prieco_core_base::WebDocument].
    pub meta_ks: Keyspace,

    /// IVF buckets directory.
    pub vector_path: String,

    /// Work counters, only benchmark indexes have them.
    pub meter: Option<Arc<WorkMeter>>,
}
impl PriecoIndex {
    /// Opens or creates an index in its own directory.
    ///
    /// Uses `dir/tantivy`, `dir/meta` and `dir/vectors`, with the same
    /// schema and settings as the official index.
    /// Searches on one thread and has a [WorkMeter], so its work can be counted.
    ///
    /// # Arguments
    ///
    /// * `dir` - Directory of the index, created when missing.
    ///
    /// # Returns
    ///
    /// Opened index.
    ///
    /// # Panics
    ///
    /// If a directory or database can't be opened. Start-up only.
    pub fn open(dir: &str) -> Self {
        let tantivy_path = format!("{}/tantivy", dir);
        let meta_path = format!("{}/meta", dir);
        let vector_path = format!("{}/vectors", dir);

        create_dir_all(&tantivy_path).expect("Failed to create Tantivy directory");
        create_dir_all(&vector_path).expect("Failed to create vector directory");

        // Tantivy
        let mut tantivy_index = load_tantivy(&tantivy_path, next_tantivy_schema());
        tantivy_index.set_executor(Executor::single_thread());
        let tantivy = Arc::new(tantivy_index);
        let reader = Arc::new(load_tantivy_reader(&tantivy));
        let query_parser = load_query_parser(&tantivy);

        // Meta
        let meta_db = load_meta_db(&meta_path);
        let meta_ks = load_meta_ks(&meta_db);

        PriecoIndex {
            tantivy,
            reader,
            query_parser,

            meta_db,
            meta_ks,

            vector_path,

            meter: Some(Arc::new(WorkMeter::default())),
        }
    }
}

/// Official index of this node, made of the globals above.
pub static PRIECO_INDEX: Lazy<Arc<PriecoIndex>> = Lazy::new(|| {
    Arc::new(PriecoIndex {
        tantivy: TANTIVY_INDEX.clone(),
        reader: TANTIVY_READER.clone(),
        query_parser: TANTIVY_QUERY_PARSER.clone(),

        meta_db: PRIECO_META.meta_db.clone(),
        meta_ks: PRIECO_META.meta_ks.clone(),

        vector_path: PRIECO_CONFIG.vector_path.clone(),

        meter: None,
    })
});

// Multilang tokenization
/// Tantivy tokenizer for all languages, uses charabia. Tokens are lemmas of words.
#[derive(Clone)]
pub struct Multilingual(Arc<CHARABIA_TOKENIZER<'static>>);

impl Multilingual {
    /// Creates tokenizer. Leaks one builder, call it once per index.
    pub fn new() -> Self {
        let builder: &'static mut TokenizerBuilder<Vec<u8>> =
            Box::leak(Box::new(TokenizerBuilder::default()));
        Self(Arc::new(builder.build()))
    }
}

impl Default for Multilingual {
    fn default() -> Self {
        Self::new()
    }
}

/// Token stream of [Multilingual]: tokens and the current one.
pub struct MultiStream(std::vec::IntoIter<Token>, Option<Token>);

impl TokenStream for MultiStream {
    fn advance(&mut self) -> bool {
        self.1 = self.0.next();
        self.1.is_some()
    }
    fn token(&self) -> &Token {
        self.1.as_ref().unwrap()
    }
    fn token_mut(&mut self) -> &mut Token {
        self.1.as_mut().unwrap()
    }
}

impl TANTIVY_TOKENIZER for Multilingual {
    type TokenStream<'a> = MultiStream;

    fn token_stream(&mut self, text: &str) -> MultiStream {
        let tokens: Vec<Token> = self
            .0
            .tokenize(text)
            .filter(|t| t.is_word())
            .enumerate()
            .map(|(i, t)| Token {
                offset_from: t.byte_start,
                offset_to: t.byte_end,
                position: i,
                text: t.lemma().to_string(),
                position_length: 1,
            })
            .collect();
        MultiStream(tokens.into_iter(), None)
    }
}

/// Word splitter of [stem_text].
static STEM_TOKENIZER: Lazy<Multilingual> = Lazy::new(Multilingual::new);

/// Stems every word of a text with the Snowball stemmer of its language.
///
/// Words are split by [Multilingual], stemmed from their original lowercased form,
/// so stemmers see diacritics, and joined with spaces.
/// The stemmed fields fold the result with [Multilingual] again.
/// Language without a stemmer ('all', empty) is detected from the first word.
///
/// # Arguments
///
/// * `text` - Page text or query.
/// * `lang` - Language code like 'en', 'cs' or 'ces'.
///
/// # Returns
///
/// Stemmed words, empty when no stemmer fits the language.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn stem_text(text: &str, lang: &str) -> String {
    let mut tokens = STEM_TOKENIZER
        .0
        .tokenize(text)
        .filter(|t| t.is_word())
        .peekable();

    // Stemmer of the language, else of the detected one
    let stemmer = match Stemmer::try_from_name(lang) {
        Ok(stemmer) => stemmer,
        Err(_) => match tokens
            .peek()
            .and_then(|t| t.language)
            .and_then(|l| Stemmer::try_from_name(l.code()).ok())
        {
            Some(stemmer) => stemmer,
            None => return String::new(),
        },
    };

    // Stem words
    let mut stemmed = String::with_capacity(text.len());
    for token in tokens {
        let word = match text.get(token.byte_start..token.byte_end) {
            Some(word) => word.to_lowercase(),
            None => continue,
        };
        stemmed.push_str(&stemmer.stem(&word));
        stemmed.push(' ');
    }

    stemmed
}
