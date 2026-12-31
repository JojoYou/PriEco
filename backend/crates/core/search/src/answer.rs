//! # Answer
//!
//! Finds the passage of the top results that answers the query best, shown in a box above results.
//!
//! ## Architecture
//!
//! 1. [**Accents**:][run] Query words typed without accents get them from the top [ANSWER_RESULTS],
//!    if only the accented word is there.
//! 2. [**Split**:][page_sentences] Description and content of the top [ANSWER_RESULTS] into sentences.
//! 3. [**Filter**:][page_text] Only pages with enough [prose][is_prose] and a sentence [about the query][covers_query].
//! 4. [**Page**:][run] [RERANKER] scores the text of every page without its title, best one wins.
//!     * Logit has to be at least [ANSWER_MIN_LOGIT].
//!     * Lower results lose [RANK_PENALTY] per position.
//! 5. [**Highlight**:][run] [RERANKER] scores sentences of this page, best one is highlighted.
//!
//! Words of every language are in 'answer.json', a language uses its own and English ones.
//! 'all' and other languages use all of them. Query words are compared without accents.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-20
//! * Last Modified: 2026-12-31

/*
  Import external libraries
*/
use ahash::AHashMap;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/*
  Import own libraries
*/
use prieco_core_base::{SearchResult, colors, get_datetime};
use prieco_core_query::RERANKER;

/*
  Constants
*/
/// Top results whose text is scored.
pub const ANSWER_RESULTS: usize = 10;
/// Logit lost per result position when picking.
const RANK_PENALTY: f32 = 0.3;
/// Lowest reranker logit of a shown page text.
pub const ANSWER_MIN_LOGIT: f32 = 3.0;
/// Shortest and longest highlighted sentence, in characters.
const SENTENCE_CHARS: std::ops::RangeInclusive<usize> = 25..=300;
/// Shortest and longest shown text, in characters.
const SHOWN_CHARS: std::ops::RangeInclusive<usize> = 120..=600;

/// Highest share of capitalized words in prose.
const CAPITAL_SHARE: f32 = 0.6;
/// Share added to [CAPITAL_SHARE] in languages that capitalize nouns.
const NOUN_CAPITAL_SHARE: f32 = 0.2;
/// Share taken from [CAPITAL_SHARE] when 4 or more capitalized words follow each other.
const RUN_CAPITAL_SHARE: f32 = 0.2;
/// Marks of a question.
const QUESTION_MARKS: [char; 4] = ['?', '？', '؟', '\u{037E}'];

/// Words of one language in 'answer.json', every entry is a regex.
#[derive(Deserialize, Default, Clone)]
struct LanguageWords {
    /// Query words that don't say what the query is about, lowercase.
    #[serde(default)]
    question_words: Vec<String>,
    /// Starts of questions.
    #[serde(default)]
    question_starts: Vec<String>,
    /// Ends of questions.
    #[serde(default)]
    question_ends: Vec<String>,
    /// Words that start a sentence, show where a heading without punctuation ends.
    #[serde(default)]
    sentence_starts: Vec<String>,
    /// Website notices and ads.
    #[serde(default)]
    junk: Vec<String>,
    /// Words with a dot that don't end a sentence, without the dot.
    #[serde(default)]
    abbreviations: Vec<String>,
    /// Nouns start with a capital letter.
    #[serde(default)]
    capitalized_nouns: bool,
}

/// Regexes of one language.
pub struct Rules {
    /// Questions, emojis, website notices and ads.
    junk: Regex,
    sentence_start: Regex,
    /// Without accents.
    question_word: Regex,
    /// Without accents.
    question: Regex,
    /// One letter, short numbers and abbreviations.
    abbreviation: Regex,
    /// Highest share of capitalized words in prose.
    capital_share: f32,
}

/// Language code → [Rules] of its and English words, 'all' has words of every language.
pub static RULES: Lazy<AHashMap<String, Rules>> = Lazy::new(|| {
    let languages: AHashMap<String, LanguageWords> =
        serde_json::from_str(include_str!("../../../../data/answer.json"))
            .expect("Error: answer.json format does not match required schema.");
    let english = languages.get("en").cloned().unwrap_or_default();

    let mut sets: Vec<(String, Vec<&LanguageWords>, f32)> = languages
        .iter()
        .map(|(lang, words)| {
            let capital_share = match words.capitalized_nouns {
                true => CAPITAL_SHARE + NOUN_CAPITAL_SHARE,
                false => CAPITAL_SHARE,
            };
            (lang.clone(), vec![&english, words], capital_share)
        })
        .collect();
    sets.push((
        String::from("all"),
        languages.values().collect(),
        CAPITAL_SHARE,
    ));

    let mut rules = AHashMap::new();
    for (lang, set, capital_share) in sets {
        let join = |list: fn(&LanguageWords) -> &[String]| {
            set.iter()
                .flat_map(|words| list(words))
                .map(String::as_str)
                .collect::<Vec<&str>>()
                .join("|")
        };
        let regex = |pattern: String| {
            Regex::new(&pattern).expect("Error: answer.json has an invalid regex.")
        };
        let fold = |text: String| {
            text.nfd()
                .filter(|c| !is_combining_mark(*c))
                .collect::<String>()
        };

        let question_starts = fold(join(|words| &words.question_starts));
        let question_ends = fold(join(|words| &words.question_ends));
        let question = match question_ends.is_empty() {
            true => format!(r"(?i)^(?:{})\s+\S", question_starts),
            false => format!(r"(?i)^(?:{})\s+\S|(?:{})$", question_starts, question_ends),
        };

        rules.insert(
            lang,
            Rules {
                junk: regex(format!(
                    r"(?i)[?？؟\x{{037E}}|\x{{2600}}-\x{{27BF}}\x{{2B00}}-\x{{2BFF}}\x{{1F300}}-\x{{1FAFF}}]|{}",
                    join(|words| &words.junk)
                )),
                sentence_start: regex(format!("^(?:{})$", join(|words| &words.sentence_starts))),
                question_word: regex(format!(
                    "^(?:{})$",
                    fold(join(|words| &words.question_words))
                )),
                question: regex(question),
                abbreviation: regex(format!(
                    r"(?i)^\(?(?:\w|\d\d|{})\.$",
                    join(|words| &words.abbreviations)
                )),
                capital_share,
            },
        );
    }
    rules
});

/// Best sentence with the text around it and source page.
#[derive(Serialize)]
pub struct Answer {
    /// Text before, empty if there is none.
    pub before: String,
    pub sentence: String,
    /// Text after, empty if there is none.
    pub after: String,

    pub url: String,
    pub title: String,
    pub domain: String,
    pub favicon: String,
}

/// True if `query` in `lang` is a question.
pub fn question(query: &str, lang: &str) -> bool {
    let query = query.trim();
    query.ends_with(QUESTION_MARKS)
        || RULES
            .get(lang)
            .unwrap_or_else(|| &RULES["all"])
            .question
            .is_match(
                &query
                    .nfd()
                    .filter(|c| !is_combining_mark(*c))
                    .collect::<String>(),
            )
}

/// Finds the best answer in the top results.
///
/// # Arguments
///
/// * `query` - Query.
/// * `lang` - Language code.
/// * `results` - Results, best first.
///
/// # Returns
///
/// `None` if no page is good enough or the reranker fails.
pub async fn run(query: &str, lang: &str, results: &[SearchResult]) -> Option<Answer> {
    let rules = RULES.get(lang).unwrap_or_else(|| &RULES["all"]);
    let fold = |word: &str| -> String { word.nfd().filter(|c| !is_combining_mark(*c)).collect() };

    let mut counts: AHashMap<String, usize> = AHashMap::new();
    for result in results.iter().take(ANSWER_RESULTS) {
        for text in [&result.title, &result.description, &result.content] {
            for word in text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
            {
                *counts.entry(word.to_lowercase()).or_default() += 1;
            }
        }
    }

    let mut accented: AHashMap<String, (&str, usize)> = AHashMap::new();
    for (word, &count) in &counts {
        let best = accented.entry(fold(word)).or_insert((word.as_str(), 0));
        if count > best.1 {
            *best = (word.as_str(), count);
        }
    }
    let query: String = query
        .split_inclusive(|c: char| !c.is_alphanumeric())
        .map(|piece| {
            let word = piece.trim_end_matches(|c: char| !c.is_alphanumeric());
            let lower = word.to_lowercase();
            match accented.get(&lower) {
                Some((form, _)) if !counts.contains_key(&lower) && fold(&lower) == lower => {
                    piece.replacen(word, form, 1)
                }
                _ => piece.to_string(),
            }
        })
        .collect();

    let (pages, texts): (Vec<(usize, Vec<String>)>, Vec<String>) = results
        .iter()
        .take(ANSWER_RESULTS)
        .enumerate()
        .filter_map(|(rank, result)| {
            let sentences = page_sentences(rules, &result.description, &result.content);
            let text = page_text(rules, &query, &result.title, &sentences)?;
            Some(((rank, sentences), text))
        })
        .unzip();

    let (logit, rank, sentences) = score(&query, &texts)
        .await?
        .into_iter()
        .zip(&pages)
        .filter(|(logit, _)| *logit >= ANSWER_MIN_LOGIT)
        .map(|(logit, (rank, sentences))| (logit - RANK_PENALTY * *rank as f32, *rank, sentences))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let result = &results[rank];
    println!(
        "Answer logit: {:.2} {}",
        logit + RANK_PENALTY * rank as f32,
        result.domain
    );

    let (candidates, passages): (Vec<usize>, Vec<String>) = (0..sentences.len())
        .filter(|&i| {
            SENTENCE_CHARS.contains(&sentences[i].chars().count())
                && !sentences[i].ends_with('…')
                && prose(rules, &sentences[i])
        })
        .map(|i| (i, format!("{}. {}", result.title, sentences[i])))
        .unzip();
    let (best, _) = candidates
        .into_iter()
        .zip(score(&query, &passages).await?)
        .max_by(|a, b| a.1.total_cmp(&b.1))?;

    let (first, last) = window(rules, sentences, best);
    Some(Answer {
        before: sentences[first..best].join(" "),
        sentence: sentences[best].clone(),
        after: sentences[best + 1..=last].join(" "),
        url: result.url.clone(),
        title: result.title.clone(),
        domain: result.domain.clone(),
        favicon: result.favicon.clone(),
    })
}

/// Reranker logits of `passages`, `None` if it fails.
async fn score(query: &str, passages: &[String]) -> Option<Vec<f32>> {
    RERANKER
        .score_batch(query, passages, None)
        .await
        .inspect_err(|e| {
            println!(
                "{} {}Answer failed: {}{}",
                get_datetime(),
                colors::RED,
                e,
                colors::RESET
            )
        })
        .ok()
}

/// [Prose][is_prose] of a page for scoring.
///
/// `None` if there isn't enough, it isn't about the query or it's mostly questions.
pub fn page_text(rules: &Rules, query: &str, title: &str, sentences: &[String]) -> Option<String> {
    let about_query = sentences.iter().any(|s| {
        SENTENCE_CHARS.contains(&s.chars().count())
            && !s.ends_with('…')
            && prose(rules, s)
            && covers_query(rules, query, &format!("{} {}", title, s))
    });
    let questions = sentences
        .iter()
        .filter(|s| s.contains(QUESTION_MARKS))
        .count();
    let text: String = sentences
        .iter()
        .filter(|s| prose(rules, s))
        .flat_map(|s| s.chars().chain([' ']))
        .take(*SHOWN_CHARS.end())
        .collect();

    (about_query
        && questions * 3 <= sentences.len()
        && text.chars().count() >= *SHOWN_CHARS.start())
    .then_some(text)
}

/// Sentences of a page: description, then content, without headings and repeated sentences.
///
/// If content has the description in it, only content from there on is used,
/// because headings are before it.
pub fn page_sentences(rules: &Rules, description: &str, content: &str) -> Vec<String> {
    let start = description.trim().trim_end_matches(['.', '…']).trim_end();
    let all = match content.find(start) {
        Some(position) => split_sentences(rules, &content[position..], true),
        None => [
            split_sentences(rules, description, false),
            split_sentences(rules, content, true),
        ]
        .concat(),
    };

    let mut sentences: Vec<String> = Vec::with_capacity(all.len());
    for sentence in all {
        let text = sentence.trim_end_matches('…');
        if text.contains(char::is_alphabetic) && !sentences.iter().any(|s| s.contains(text)) {
            sentences.push(sentence);
        }
    }
    sentences
}

/// Splits text into sentences without [headings][strip_heading].
///
/// Unfinished end of the text loses its last word and ends with '…'.
/// `cut` means that text without punctuation at the end is unfinished.
pub fn split_sentences(rules: &Rules, text: &str, cut: bool) -> Vec<String> {
    let text = text
        .replace('。', "。 ")
        .replace('！', "！ ")
        .replace('？', "？ ")
        .replace('؟', "؟ ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut sentences = Vec::new();
    let mut start = 0;

    for (i, word) in words.iter().enumerate() {
        let word = word.trim_end_matches(['"', '”', '“', '’', '»', ')', ']']);
        let ends = word.ends_with(['.', '!', '?', '…', '。', '！', '？', '؟', '\u{037E}'])
            && match words.get(i + 1) {
                Some(next) => {
                    !next.starts_with(char::is_lowercase) && !rules.abbreviation.is_match(word)
                }
                None => !word.ends_with("..") && !word.ends_with('…'),
            };
        if ends {
            sentences.push(strip_heading(rules, &words[start..=i]).join(" "));
            start = i + 1;
        }
    }

    if let Some((last, rest)) = words[start..].split_last() {
        if !cut && !last.ends_with("..") && !last.ends_with('…') {
            sentences.push(strip_heading(rules, &words[start..]).join(" "));
        } else if !rest.is_empty() {
            let rest = strip_heading(rules, rest).join(" ");
            sentences.push(format!("{}…", rest.trim_end_matches(',')));
        }
    }
    sentences
}

/// Words of a sentence without a heading stuck to its start.
///
/// Heading has mostly capital letters and is followed by a sentence start and a lowercase word.
pub fn strip_heading<'a, 'b>(rules: &Rules, words: &'b [&'a str]) -> &'b [&'a str] {
    let start = (1..words.len().saturating_sub(1)).find(|&i| {
        rules.sentence_start.is_match(words[i])
            && words[i + 1].starts_with(char::is_lowercase)
            && !words[i - 1].ends_with([',', ';', ':'])
            && capital_share(&words[..i]) >= rules.capital_share
    });
    &words[start.unwrap_or(0)..]
}

/// First and last sentence to show around `best`, as many as fit in [SHOWN_CHARS].
///
/// Stops at text that isn't [prose][is_prose], the sentences next to `best` only can't be junk.
pub fn window(rules: &Rules, sentences: &[String], best: usize) -> (usize, usize) {
    let length = |i: usize| sentences[i].chars().count() + 1;
    let (mut first, mut last) = (best, best);
    let mut total = length(best);

    loop {
        let old_total = total;
        let fits = |i: usize, total: usize| {
            total + length(i) <= *SHOWN_CHARS.end()
                && (prose(rules, &sentences[i])
                    || (i.abs_diff(best) == 1 && !rules.junk.is_match(&sentences[i])))
        };

        if last + 1 < sentences.len() && fits(last + 1, total) {
            last += 1;
            total += length(last);
        }
        if first > 0 && fits(first - 1, total) {
            first -= 1;
            total += length(first);
        }
        if total == old_total {
            return (first, last);
        }
    }
}

/// False for junk, headings, menus and product names, they have mostly capital letters.
pub fn prose(rules: &Rules, sentence: &str) -> bool {
    let words: Vec<&str> = sentence.split_whitespace().collect();
    let share = capital_share(&words);

    let (mut run, mut longest_run) = (0, 0);
    for word in words {
        match word.chars().find(|c| c.is_alphanumeric()) {
            Some(c) if c.is_uppercase() => {
                run += 1;
                longest_run = longest_run.max(run);
                if word.ends_with([',', ';', ':']) {
                    run = 0;
                }
            }
            Some(c) if c.is_lowercase() => run = 0,
            _ => {}
        }
    }

    !rules.junk.is_match(sentence)
        && share <= rules.capital_share
        && longest_run < 6
        && (longest_run < 4 || share <= rules.capital_share - RUN_CAPITAL_SHARE)
}

/// Share of words that start with a capital letter, numbers don't count.
pub fn capital_share(words: &[&str]) -> f32 {
    let letters = || {
        words
            .iter()
            .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
    };
    let capital = letters().filter(|c| c.is_uppercase()).count();
    let lowercase = letters().filter(|c| c.is_lowercase()).count();
    capital as f32 / (capital + lowercase).max(1) as f32
}

/// True if `text` has the important query words: all of one or two, more than half of more.
///
/// Word endings and accents can differ. Languages without spaces always pass.
pub fn covers_query(rules: &Rules, query: &str, text: &str) -> bool {
    let (query, text) = (query.to_lowercase(), text.to_lowercase());
    if query.contains(|c| matches!(c, '\u{0E00}'..='\u{0E7F}' | '\u{2E80}'..='\u{D7AF}')) {
        return true;
    }
    let query: String = query.nfd().filter(|c| !is_combining_mark(*c)).collect();
    let text: String = text.nfd().filter(|c| !is_combining_mark(*c)).collect();

    let words = |text| str::split(text, |c: char| !c.is_alphanumeric());
    let stems: Vec<String> = words(&query)
        .filter(|word| word.chars().count() >= 3 && !rules.question_word.is_match(word))
        .map(|word| {
            word.chars()
                .take((word.chars().count() - 2).max(4))
                .collect()
        })
        .collect();
    let found = stems
        .iter()
        .filter(|stem| words(&text).any(|word| word.starts_with(stem.as_str())))
        .count();

    found == stems.len() || (stems.len() > 2 && found * 2 > stems.len())
}
