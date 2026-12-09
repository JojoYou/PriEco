//! # Query understanding
//!
//! [get_store] synonyms, [MATCHERS] intent, [QU_PIPELINE] entities,
//! [SPELL_CHECKER], [BANGS], [COUNTRY_TO_LANG].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-09
//!
//! ## Planned Improvements
//!
//! - [ ] Spell checker in more languages than English

/*
  Import system libraries
*/
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/*
  Import external libraries
*/
use ahash::{AHashMap, AHashSet};
use aho_corasick::{AhoCorasick, MatchKind};
use fst::Map as FstMap;
use once_cell::sync::Lazy;
use parking_lot::RwLock;
use rkyv::{Archive, Archived, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize, access};
use serde::{Deserialize, Serialize};
use symspell::{SymSpell, UnicodeStringStrategy};

/*
  Import own libraries
*/
use prieco_core_base::{STATIC_DIR, colors, read_file};

/*
  Country
*/
/// GeoLite2 Country database, built in.
pub static GEOIP_DB: &[u8] = include_bytes!("../../../../data/GeoLite2-Country.mmdb");
/// Reader of [GEOIP_DB].
pub static GEOIP_READER: Lazy<maxminddb::Reader<&'static [u8]>> =
    Lazy::new(|| maxminddb::Reader::from_source(GEOIP_DB).expect("Failed to load GeoIP DB"));

/// Country code → main language code. Default language for a location.
pub static COUNTRY_TO_LANG: Lazy<Arc<AHashMap<&'static str, &'static str>>> = Lazy::new(|| {
    let mut map = AHashMap::with_capacity(200);

    // Direct mappings
    map.insert("de", "de");
    map.insert("at", "de");
    map.insert("ch", "de");
    map.insert("fr", "fr");
    map.insert("es", "es");
    map.insert("mx", "es");
    map.insert("ar", "es");
    map.insert("cl", "es");
    map.insert("co", "es");
    map.insert("pe", "es");
    map.insert("pt", "pt");
    map.insert("br", "pt");
    map.insert("us", "en");
    map.insert("gb", "en");
    map.insert("au", "en");
    map.insert("nz", "en");
    map.insert("ie", "en");
    map.insert("ca", "all"); // fallback to All
    map.insert("it", "it");
    map.insert("is", "is");
    map.insert("id", "id");
    map.insert("lv", "lv");
    map.insert("lt", "lt");
    map.insert("hu", "hu");
    map.insert("nl", "nl");
    map.insert("no", "no");
    map.insert("pl", "pl");
    map.insert("ro", "ro");
    map.insert("sk", "sk");
    map.insert("fi", "fi");
    map.insert("tr", "tr");
    map.insert("bg", "bg");
    map.insert("ru", "ru");
    map.insert("rs", "sr");
    map.insert("si", "sl");
    map.insert("se", "sv");
    map.insert("gr", "el");
    map.insert("cz", "cs");
    map.insert("dk", "da");
    map.insert("jp", "ja");
    map.insert("kr", "ko");

    // === Closest language mappings ===
    map.insert("cy", "el"); // Cyprus → Greek
    map.insert("il", "he"); // Israel → Hebrew

    // Arabic world
    for c in [
        "sa", "ae", "eg", "dz", "ma", "tn", "ye", "om", "iq", "jo", "ps", "kw", "qa", "bh", "ly",
        "sd", "sy",
    ] {
        map.insert(c, "ar");
    }

    // Former USSR → Russian
    for c in ["uz", "kz", "kg", "tj", "by", "ua", "am", "az", "ge"] {
        map.insert(c, "ru");
    }

    // Chinese-speaking (no zh support) → All fallback
    for c in ["sg", "hk", "mo", "tw", "cn"] {
        map.insert(c, "all");
    }

    // South Asia → English
    for c in ["in", "pk", "bd", "np", "lk"] {
        map.insert(c, "en");
    }

    // Africa & rest → English
    for c in ["ng", "za", "ke", "gh", "tz", "ug", "zm", "zw", "mw"] {
        map.insert(c, "en");
    }

    Arc::new(map)
});

/*
  Synonyms
*/
/// Synonyms of one language.
pub struct LangSynonyms {
    /// Word → row.
    index: FstMap<&'static [u8]>,
    /// Synonyms per row.
    rows: Vec<Box<[Box<str>]>>,
}

/// Built in synonym files of a language: (fst, rows).
fn get_synonym_bytes(lang: &str) -> Option<(&'static [u8], &'static [u8])> {
    match lang {
        "ar" => Some((
            include_bytes!("../../../../data/synonyms/ar.fst"),
            include_bytes!("../../../../data/synonyms/ar.rows.bin"),
        )),
        "bg" => Some((
            include_bytes!("../../../../data/synonyms/bg.fst"),
            include_bytes!("../../../../data/synonyms/bg.rows.bin"),
        )),
        "ca" => Some((
            include_bytes!("../../../../data/synonyms/ca.fst"),
            include_bytes!("../../../../data/synonyms/ca.rows.bin"),
        )),
        "da" => Some((
            include_bytes!("../../../../data/synonyms/da.fst"),
            include_bytes!("../../../../data/synonyms/da.rows.bin"),
        )),
        "en" => Some((
            include_bytes!("../../../../data/synonyms/en.fst"),
            include_bytes!("../../../../data/synonyms/en.rows.bin"),
        )),
        "et" => Some((
            include_bytes!("../../../../data/synonyms/et.fst"),
            include_bytes!("../../../../data/synonyms/et.rows.bin"),
        )),
        "fi" => Some((
            include_bytes!("../../../../data/synonyms/fi.fst"),
            include_bytes!("../../../../data/synonyms/fi.rows.bin"),
        )),
        "he" => Some((
            include_bytes!("../../../../data/synonyms/he.fst"),
            include_bytes!("../../../../data/synonyms/he.rows.bin"),
        )),
        "hr" => Some((
            include_bytes!("../../../../data/synonyms/hr.fst"),
            include_bytes!("../../../../data/synonyms/hr.rows.bin"),
        )),
        "hu" => Some((
            include_bytes!("../../../../data/synonyms/hu.fst"),
            include_bytes!("../../../../data/synonyms/hu.rows.bin"),
        )),
        "is" => Some((
            include_bytes!("../../../../data/synonyms/is.fst"),
            include_bytes!("../../../../data/synonyms/is.rows.bin"),
        )),
        "lt" => Some((
            include_bytes!("../../../../data/synonyms/lt.fst"),
            include_bytes!("../../../../data/synonyms/lt.rows.bin"),
        )),
        "lv" => Some((
            include_bytes!("../../../../data/synonyms/lv.fst"),
            include_bytes!("../../../../data/synonyms/lv.rows.bin"),
        )),
        "nb" => Some((
            include_bytes!("../../../../data/synonyms/nb.fst"),
            include_bytes!("../../../../data/synonyms/nb.rows.bin"),
        )),
        "nn" => Some((
            include_bytes!("../../../../data/synonyms/nn.fst"),
            include_bytes!("../../../../data/synonyms/nn.rows.bin"),
        )),
        "no" => Some((
            include_bytes!("../../../../data/synonyms/no.fst"),
            include_bytes!("../../../../data/synonyms/no.rows.bin"),
        )),
        "ro" => Some((
            include_bytes!("../../../../data/synonyms/ro.fst"),
            include_bytes!("../../../../data/synonyms/ro.rows.bin"),
        )),
        "sk" => Some((
            include_bytes!("../../../../data/synonyms/sk.fst"),
            include_bytes!("../../../../data/synonyms/sk.rows.bin"),
        )),
        "sl" => Some((
            include_bytes!("../../../../data/synonyms/sl.fst"),
            include_bytes!("../../../../data/synonyms/sl.rows.bin"),
        )),
        "sr" => Some((
            include_bytes!("../../../../data/synonyms/sr.fst"),
            include_bytes!("../../../../data/synonyms/sr.rows.bin"),
        )),
        "sv" => Some((
            include_bytes!("../../../../data/synonyms/sv.fst"),
            include_bytes!("../../../../data/synonyms/sv.rows.bin"),
        )),
        _ => None,
    }
}

/// Words like 'near' in all languages. They are not expanded with synonyms.
pub static LOCAL_NO_EXPAND: Lazy<AHashSet<&'static str>> = Lazy::new(|| {
    let words = vec![
        // 🇬🇧English (en)
        "near",
        "nearby",
        "close",
        "closest",
        "around",
        "by",
        "at",
        "vicinity",
        "me",
        "my",
        "here",
        "myself",
        "area",
        "neighborhood",
        "town",
        "city",
        "location",
        "place",
        "district",
        "street",
        "zip",
        "open",
        "now",
        "today",
        "tonight",
        "hours",
        "map",
        "directions",
        "distance",
        "walking",
        "driving",
        "route",
        "miles",
        "km",
        // 🇸🇰 Slovak (sk) & 🇨🇿 Czech (cs - similar behavior)
        "blízko",
        "blizko",
        "najbližšie",
        "najblizsie",
        "pri",
        "okolo",
        "mne",
        "mi",
        "tu",
        "oblasť",
        "oblast",
        "mesto",
        "miesto",
        "ulica",
        "otvorené",
        "otvorene",
        "teraz",
        "dnes",
        "večer",
        "hodiny",
        "mapa",
        "trasa",
        "vzdialenosť",
        // 🇭🇷 Croatian (hr) & 🇷🇸 Serbian (sr)
        "blizu",
        "najbliže",
        "oko",
        "kod",
        "meni",
        "mi",
        "ovdje",
        "ovde",
        "područje",
        "grad",
        "mjesto",
        "mesto",
        "otvoreno",
        "sada",
        "danas",
        "večeras",
        "mapa",
        "karta",
        "ruta",
        "udaljenost",
        // 🇸🇮 Slovenian (sl)
        "blizu",
        "najbližje",
        "okoli",
        "pri",
        "meni",
        "mi",
        "tukaj",
        "območje",
        "mesto",
        "kraj",
        "odprto",
        "zdaj",
        "danes",
        "zemljevid",
        // 🇧🇬 Bulgarian (bg)
        "близо",
        "най-близо",
        "около",
        "при",
        "мен",
        "ми",
        "тук",
        "район",
        "град",
        "място",
        "отворено",
        "сега",
        "днес",
        "карта",
        // 🇷🇴 Romanian (ro)
        "aproape",
        "lângă",
        "langa",
        "în jur",
        "mine",
        "aici",
        "zonă",
        "zona",
        "oraș",
        "oras",
        "loc",
        "stradă",
        "deschis",
        "acum",
        "astăzi",
        "hartă",
        "harta",
        // 🇭🇺 Hungarian (hu)
        "közel",
        "legközelebb",
        "körül",
        "mellett",
        "nekem",
        "itt",
        "terület",
        "város",
        "hely",
        "utca",
        "nyitva",
        "most",
        "ma",
        "térkép",
        // 🇸🇪 Swedish (sv), 🇳🇴 Norwegian (no/nb/nn), 🇩🇰 Danish (da)
        "nära",
        "nær",
        "närmaste",
        "nærmeste",
        "runt",
        "rundt",
        "mig",
        "meg",
        "här",
        "her",
        "område",
        "stad",
        "by",
        "plats",
        "sted",
        "öppen",
        "åpen",
        "åben",
        "nu",
        "idag",
        "i dag",
        "karta",
        "kart",
        "kort",
        "väg",
        "vei",
        // 🇫🇮 Finnish (fi)
        "lähellä",
        "lähin",
        "ympärillä",
        "minua",
        "minun",
        "täällä",
        "alue",
        "kaupunki",
        "paikka",
        "katu",
        "auki",
        "avoinna",
        "nyt",
        "tänään",
        "kartta",
        // 🇪🇪 Estonian (et)
        "lähedal",
        "lähim",
        "ümber",
        "minu",
        "siin",
        "piirkond",
        "linn",
        "koht",
        "avatud",
        "praegu",
        "täna",
        "kaart",
        // 🇱🇻 Latvian (lv) & 🇱🇹 Lithuanian (lt)
        "tuvu",
        "tuvākais",
        "arti",
        "arčiausiai",
        "aplink",
        "man",
        "šeit",
        "čia",
        "rajons",
        "rajonas",
        "pilsēta",
        "miestas",
        "vieta",
        "atvērts",
        "atidaryta",
        "tagad",
        "dabar",
        "šodien",
        "šiandien",
        "karte",
        "žemėlapis",
        // 🇮🇸 Icelandic (is)
        "nálægt",
        "næst",
        "kringum",
        "mig",
        "hér",
        "svæði",
        "borg",
        "staður",
        "opið",
        "núna",
        "í dag",
        "kort",
        // 🇦🇩 Catalan (ca)
        "prop",
        "a prop",
        "més proper",
        "voltant",
        "mi",
        "aquí",
        "àrea",
        "ciutat",
        "lloc",
        "carrer",
        "obert",
        "ara",
        "avui",
        "mapa",
        // 🇮🇱 Hebrew (he)
        "קרוב",
        "הכי קרוב",
        "סביב",
        "לי",
        "שלי",
        "כאן",
        "אזור",
        "עיר",
        "מקום",
        "רחוב",
        "פתוח",
        "עכשיו",
        "היום",
        "מפה",
        "כיוונים",
        // 🇸🇦 Arabic (ar)
        "قريب",
        "الأقرب",
        "حولي",
        "بجانبي",
        "لي",
        "هنا",
        "منطقة",
        "مدينة",
        "مكان",
        "شارع",
        "مفتوح",
        "الآن",
        "اليوم",
        "خريطة",
        "اتجاهات",
    ];

    let mut set = AHashSet::with_capacity(words.len());
    for w in words {
        set.insert(w);
    }
    set
});

impl LangSynonyms {
    /// Loads synonyms of `lang`, `None` if there are none.
    fn load(lang: &str) -> Option<Arc<LangSynonyms>> {
        let (fst_bytes, rows_bytes) = get_synonym_bytes(lang)?;

        let index = FstMap::new(fst_bytes).ok()?;

        let (rows, _bytes_read): (Vec<Box<[Box<str>]>>, usize) =
            bincode_next::decode_from_slice(rows_bytes, bincode_next::config::standard()).ok()?;

        Some(Arc::new(LangSynonyms { index, rows }))
    }

    /// Synonyms of `term`.
    pub fn lookup(&self, term: &str) -> Option<&[Box<str>]> {
        let id = self.index.get(term)?;
        self.rows.get(id as usize).map(|r| r.as_ref())
    }
}

/// Loaded synonyms per language.
static SYNONYM_STORES: Lazy<RwLock<std::collections::HashMap<String, Option<Arc<LangSynonyms>>>>> =
    Lazy::new(|| RwLock::new(std::collections::HashMap::new()));
/// Synonyms of `lang`, loaded on first use. `None` for unsupported languages.
pub fn get_store(lang: &str) -> Option<Arc<LangSynonyms>> {
    if let Some(entry) = SYNONYM_STORES.read().get(lang) {
        return entry.clone();
    }
    let mut w = SYNONYM_STORES.write();
    if let Some(entry) = w.get(lang) {
        return entry.clone();
    }
    let loaded = LangSynonyms::load(lang)?;
    w.insert(lang.to_string(), Some(loaded.clone()));
    Some(loaded)
}

/*
  Intent
*/
/// Query intent, the same categories as Google uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    /// Learn information.
    Informational,
    /// Action: purchase, download, sign up.
    Transactional,
    /// Research, comparing options.
    CommercialInvestigation,
    /// Reach a known domain or page.
    Navigational,
    /// Near me businesses.
    Local,
    /// Failed to determine.
    Unknown,
}

/// Intent keywords of one language.
pub struct LangMatcher {
    /// Keyword matcher.
    pub automaton: AhoCorasick,
    /// Intent per keyword.
    pub intent_map: Vec<QueryIntent>,
}

/// Keywords of one language in 'intent.json'.
#[derive(Deserialize)]
struct LanguageKeywords {
    #[serde(default)]
    informational_keywords: Vec<String>,
    #[serde(default)]
    transactional_keywords: Vec<String>,
    #[serde(default)]
    commercial_keywords: Vec<String>,
    #[serde(default)]
    local_keywords: Vec<String>,
    #[serde(default)]
    navigational_keywords: Vec<String>,
}

/// 'intent.json', language code → keywords.
#[derive(Deserialize)]
struct IntentConfig {
    #[serde(flatten)]
    languages: AHashMap<String, LanguageKeywords>,
}

/// Language code → [LangMatcher], from 'intent.json'.
pub static MATCHERS: Lazy<AHashMap<String, LangMatcher>> = Lazy::new(|| {
    let mut matchers = AHashMap::new();

    let json_data = include_str!("../../../../data/intent.json");
    let config: IntentConfig = serde_json::from_str(json_data)
        .expect("Error: intents.json format does not match required schema.");

    for (lang_code, keywords_struct) in config.languages {
        let mut patterns = Vec::new();
        let mut intent_map = Vec::new();

        let mut add_patterns = |keywords: Vec<String>, intent: QueryIntent| {
            for kw in keywords {
                let trimmed = kw.trim().to_lowercase();
                if !trimmed.is_empty() {
                    patterns.push(trimmed);
                    intent_map.push(intent);
                }
            }
        };

        add_patterns(
            keywords_struct.informational_keywords,
            QueryIntent::Informational,
        );
        add_patterns(
            keywords_struct.transactional_keywords,
            QueryIntent::Transactional,
        );
        add_patterns(
            keywords_struct.commercial_keywords,
            QueryIntent::CommercialInvestigation,
        );
        add_patterns(keywords_struct.local_keywords, QueryIntent::Local);
        add_patterns(
            keywords_struct.navigational_keywords,
            QueryIntent::Navigational,
        );

        if !patterns.is_empty() {
            let automaton = AhoCorasick::builder()
                .ascii_case_insensitive(true)
                .match_kind(MatchKind::LeftmostFirst)
                .build(&patterns)
                .expect("Failed to build AhoCorasick state machine");

            matchers.insert(
                lang_code,
                LangMatcher {
                    automaton,
                    intent_map,
                },
            );
        }
    }

    matchers
});

/*
  Entities
*/
/// Kind of entity found in query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityType {
    PersonName,
    Business,
    Place,
}

/// Entity found in query.
#[derive(Debug, Clone)]
pub struct TaggedEntity {
    /// Byte range in lowercase query.
    pub range: Range<usize>,
    /// Kind.
    pub entity_type: EntityType,
    /// Matched name.
    pub matched_text: String,
}

/// Place location.
#[derive(Archive, Deserialize, Serialize, RkyvSerialize, RkyvDeserialize, Debug, Clone)]
pub struct GeoCoords {
    pub country: String,
    pub lon: f32,
    pub lat: f32,
}

/// Place name → locations, built in as rkyv.
#[derive(Archive, Deserialize, Serialize, RkyvSerialize, RkyvDeserialize, Debug, Clone)]
pub struct EntityRegistry {
    pub places: HashMap<String, Vec<GeoCoords>>,
}

/// Finds places, businesses and person names in query.
pub struct QueryUnderstandingPipeline {
    /// Matcher of all names.
    pub automaton: AhoCorasick,
    /// Kind and name per pattern.
    pub metadata_map: Vec<(EntityType, String)>,
    /// Places with coordinates.
    pub archived_places: &'static rkyv::Archived<EntityRegistry>,
}

/// Entity finder, from built in places and 'keywords_automaton.txt'.
pub static QU_PIPELINE: Lazy<QueryUnderstandingPipeline> = Lazy::new(|| {
    macro_rules! include_bytes_aligned {
        ($path:expr) => {{
            #[repr(C, align(16))]
            struct Aligned([u8; include_bytes!($path).len()]);
            static ALIGNED: Aligned = Aligned(*include_bytes!($path));
            &ALIGNED.0
        }};
    }

    let places_bytes = include_bytes_aligned!("../../../../data/entities/places.rkyv");
    let archived_places =
        access::<Archived<EntityRegistry>, rkyv::rancor::Error>(&places_bytes[..]).unwrap();

    let keywords_str = include_str!("../../../../data/entities/keywords_automaton.txt");

    let mut patterns = Vec::new();
    let mut metadata_map = Vec::new();

    for place_name in archived_places.places.keys() {
        let name_str = place_name.as_str().to_lowercase();
        if name_str.len() > 1 {
            patterns.push(name_str.clone());
            metadata_map.push((EntityType::Place, name_str));
        }
    }

    for line in keywords_str.lines() {
        if let Some((prefix, value)) = line.split_once('|') {
            if value.trim().len() < 2 {
                continue;
            }

            let etype = match prefix {
                "BIZ" => EntityType::Business,
                "NAME" => EntityType::PersonName,
                _ => continue,
            };
            patterns.push(value.to_string());
            metadata_map.push((etype, value.to_string()));
        }
    }

    let automaton = AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .match_kind(MatchKind::LeftmostLongest)
        .build(&patterns)
        .unwrap();

    QueryUnderstandingPipeline {
        automaton,
        metadata_map,
        archived_places,
    }
});
impl QueryUnderstandingPipeline {
    /// Finds entities in query. Matches must be whole words.
    ///
    /// Longest match wins when names overlap.
    pub fn get_tags(&self, query: &str) -> Vec<TaggedEntity> {
        let query_lower = query.to_lowercase();
        let query_bytes = query_lower.as_bytes();

        self.automaton
            .find_iter(&query_lower)
            .filter_map(|mat| {
                let start = mat.start();
                let end = mat.end();

                let is_start_boundary =
                    start == 0 || !query_bytes[start - 1].is_ascii_alphanumeric();
                let is_end_boundary =
                    end == query_bytes.len() || !query_bytes[end].is_ascii_alphanumeric();

                if is_start_boundary && is_end_boundary {
                    let (etype, text) = &self.metadata_map[mat.pattern().as_usize()];
                    Some(TaggedEntity {
                        range: mat.range(),
                        entity_type: *etype,
                        matched_text: text.clone(),
                    })
                } else {
                    None
                }
            })
            .collect()
    }
}

/*
  Server-side bangs
*/
/// Bang, read from unduck 'bangs.js'.
#[derive(Deserialize, Debug, Clone)]
pub struct Bang {
    /// Domain.
    pub d: String,
    /// Trigger, e.g. 'g' for !g.
    pub t: String,
    /// URL template, query goes to '{{{s}}}'.
    pub u: String,
}
/// Trigger → [Bang], for redirects without JavaScript.
pub static BANGS: Lazy<AHashMap<String, Bang>> = Lazy::new(|| {
    let content = read_file(&format!("{}/js/unduck/bangs.js", STATIC_DIR));
    let mut map = AHashMap::new();

    if content.is_empty() {
        return map;
    }

    let blocks = content.split("},{");

    for block in blocks {
        let t = extract_val(block, "t:\"");
        let d = extract_val(block, "d:\"");
        let u = extract_val(block, "u:\"");

        if let (Some(t_val), Some(d_val), Some(u_val)) = (t, d, u) {
            map.insert(
                t_val.clone(),
                Bang {
                    t: t_val,
                    d: d_val,
                    u: u_val,
                },
            );
        }
    }

    map
});
/// Value of `key"..."` in a 'bangs.js' block.
fn extract_val(block: &str, key: &str) -> Option<String> {
    let start = block.find(key)? + key.len();
    let end = block[start..].find('"')?;
    Some(block[start..start + end].to_string())
}

/// Known popular domains from 'domains.txt'.
pub static TOP_DOMAINS: Lazy<AHashSet<&'static str>> = Lazy::new(|| {
    include_str!("../../../../data/domains.txt")
        .lines()
        .collect()
});

/*
  Spell checker
*/
/// SymSpell with English words and bigrams.
pub static SPELL_CHECKER: Lazy<Arc<SymSpell<UnicodeStringStrategy>>> = Lazy::new(|| {
    let mut symspell: SymSpell<UnicodeStringStrategy> = SymSpell::default();

    let en_dict = include_str!("../../../../data/spell_check/frequency_dictionary_en_82_765.txt")
        .trim_start_matches('\u{feff}');
    let mut word_count = 0;
    for line in en_dict.lines() {
        if symspell.load_dictionary_line(line, 0, 1, " ") {
            word_count += 1;
        }
    }
    println!(
        "{}Loaded English dictionary ({} words){}",
        colors::GREEN,
        word_count,
        colors::RESET
    );

    let en_bigrams =
        include_str!("../../../../data/spell_check/frequency_bigramdictionary_en_243_342.txt")
            .trim_start_matches('\u{feff}');
    let mut bigram_count = 0;
    for line in en_bigrams.lines() {
        if symspell.load_bigram_dictionary_line(line, 0, 2, " ") {
            bigram_count += 1;
        }
    }
    println!(
        "{}Loaded English bigrams ({} entries){}",
        colors::GREEN,
        bigram_count,
        colors::RESET
    );

    Arc::new(symspell)
});
