//! # Answer
//!
//! Finds the passage of the top results that answers the query best, shown in a box above results.
//!
//! ## Architecture
//!
//! 1. [**Split**:][page_sentences] Description and content of the top [ANSWER_RESULTS] into sentences.
//! 2. [**Filter**:][page_text] Only pages with enough [prose][is_prose] and a [sentence][is_candidate] [about the query][covers_query].
//! 3. [**Page**:][run] [RERANKER] scores the text of every page without its title, best one wins.
//!     * Logit has to be at least [ANSWER_MIN_LOGIT].
//!     * Lower results lose [RANK_PENALTY] per position.
//! 4. [**Highlight**:][run] [RERANKER] scores sentences of this page, best one is highlighted.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-20
//! * Last Modified: 2026-12-20

/*
  Import external libraries
*/
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;

/*
  Import own libraries
*/
use prieco_core_base::{SearchResult, colors};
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

/// Questions, emojis, website notices and ads.
static JUNK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?i)[?？|\x{2600}-\x{27BF}\x{2B00}-\x{2BFF}\x{1F300}-\x{1FAFF}]",
        r"|this (web)?site|our website|uses? cookies|accept cookies|enable javascript",
        r"|terms of (service|use)|privacy policy|all rights reserved|click here",
        r"|(explore|discover) the|delve into|(learn|read) more|(try|use) our",
    ))
    .unwrap()
});
/// Words that start a sentence, show where a heading without punctuation ends.
static SENTENCE_START_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(The|An|In|As|To|If|When|While|It|This|These|That|There|You|Your|We|Our|They|For|With",
        r"|However|Before|After|Once|Although|Since|Because|Most|Many|Some)$",
    ))
    .unwrap()
});
/// Query words that don't say what the query is about.
static QUESTION_WORD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(how|what|when|where|which|who|whose|why|does|did|can|are|was|has|have|the|and|for|you",
        r"|your|with|from|that|this|get|make|best|should|would|could|about)$",
    ))
    .unwrap()
});
static YES_NO_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?i)^(is|are|was|were|am|does|do|did|can|could|will|would|should|shall|has|have|had",
        r"|may|might|must|isn't|aren't|doesn't|don't|can't|won't)\s+\S",
    ))
    .unwrap()
});
/// Words with a dot that don't end a sentence: one letter, short numbers and abbreviations.
static ABBREVIATION_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?i)^\(?(\w|\d\d|mrs?|ms|dr|prof|st|vs|etc|e\.g|i\.e|approx|no|inc|ltd|co|corp|jr|sr|u\.s|u\.k",
        r"|napr|tzv|resp|ing|mgr)\.$",
    ))
    .unwrap()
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

pub fn question(query: &str) -> bool {
    let query = query.trim();
    query.ends_with(['?', '？']) || YES_NO_RE.is_match(query)
}

/// Finds the best answer in the top results.
///
/// # Arguments
///
/// * `query` - Query.
/// * `results` - Results, best first.
///
/// # Returns
///
/// `None` if no page is good enough or the reranker fails.
pub async fn run(query: &str, results: &[SearchResult]) -> Option<Answer> {
    let (pages, texts): (Vec<(usize, Vec<String>)>, Vec<String>) = results
        .iter()
        .take(ANSWER_RESULTS)
        .enumerate()
        .filter_map(|(rank, result)| {
            let sentences = page_sentences(&result.description, &result.content);
            let text = page_text(query, &result.title, &sentences)?;
            Some(((rank, sentences), text))
        })
        .unzip();

    let (logit, rank, sentences) = score(query, &texts)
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
        .filter(|&i| candidate(&sentences[i]))
        .map(|i| (i, format!("{}. {}", result.title, sentences[i])))
        .unzip();
    let (best, _) = candidates
        .into_iter()
        .zip(score(query, &passages).await?)
        .max_by(|a, b| a.1.total_cmp(&b.1))?;

    let (first, last) = window(sentences, best);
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
        .inspect_err(|e| println!("{}Answer failed: {}{}", colors::RED, e, colors::RESET))
        .ok()
}

/// [Prose][is_prose] of a page for scoring.
///
/// `None` if there isn't enough, it isn't about the query or it's mostly questions.
fn page_text(query: &str, title: &str, sentences: &[String]) -> Option<String> {
    let about_query = sentences
        .iter()
        .any(|s| candidate(s) && covers_query(query, &format!("{} {}", title, s)));
    let questions = sentences.iter().filter(|s| s.contains(['?', '？'])).count();
    let text: String = sentences
        .iter()
        .filter(|s| prose(s))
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
fn page_sentences(description: &str, content: &str) -> Vec<String> {
    let start = description.trim().trim_end_matches(['.', '…']).trim_end();
    let all = match content.find(start) {
        Some(position) => split_sentences(&content[position..], true),
        None => [
            split_sentences(description, false),
            split_sentences(content, true),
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
fn split_sentences(text: &str, cut: bool) -> Vec<String> {
    let text = text
        .replace('。', "。 ")
        .replace('！', "！ ")
        .replace('？', "？ ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut sentences = Vec::new();
    let mut start = 0;

    for (i, word) in words.iter().enumerate() {
        let word = word.trim_end_matches(['"', '”', '“', '’', '»', ')', ']']);
        let ends = word.ends_with(['.', '!', '?', '…', '。', '！', '？'])
            && match words.get(i + 1) {
                Some(next) => {
                    !next.starts_with(char::is_lowercase) && !ABBREVIATION_RE.is_match(word)
                }
                None => !word.ends_with("..") && !word.ends_with('…'),
            };
        if ends {
            sentences.push(strip_heading(&words[start..=i]).join(" "));
            start = i + 1;
        }
    }

    if let Some((last, rest)) = words[start..].split_last() {
        if !cut && !last.ends_with("..") && !last.ends_with('…') {
            sentences.push(strip_heading(&words[start..]).join(" "));
        } else if !rest.is_empty() {
            let rest = strip_heading(rest).join(" ");
            sentences.push(format!("{}…", rest.trim_end_matches(',')));
        }
    }
    sentences
}

/// Words of a sentence without a heading stuck to its start.
///
/// Heading has mostly capital letters and is followed by [SENTENCE_START_RE] and a lowercase word.
fn strip_heading<'a, 'b>(words: &'b [&'a str]) -> &'b [&'a str] {
    let start = (1..words.len().saturating_sub(1)).find(|&i| {
        SENTENCE_START_RE.is_match(words[i])
            && words[i + 1].starts_with(char::is_lowercase)
            && !words[i - 1].ends_with([',', ';', ':'])
            && capital_share(&words[..i]) >= 0.6
    });
    &words[start.unwrap_or(0)..]
}

/// First and last sentence to show around `best`, as many as fit in [SHOWN_CHARS].
///
/// Stops at text that isn't [prose][is_prose], the sentences next to `best` only can't be junk.
fn window(sentences: &[String], best: usize) -> (usize, usize) {
    let length = |i: usize| sentences[i].chars().count() + 1;
    let (mut first, mut last) = (best, best);
    let mut total = length(best);

    loop {
        let old_total = total;
        let fits = |i: usize, total: usize| {
            total + length(i) <= *SHOWN_CHARS.end()
                && (prose(&sentences[i])
                    || (i.abs_diff(best) == 1 && !JUNK_RE.is_match(&sentences[i])))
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

/// True if a sentence can be highlighted: good length, finished and [prose][is_prose].
fn candidate(sentence: &str) -> bool {
    SENTENCE_CHARS.contains(&sentence.chars().count())
        && !sentence.ends_with('…')
        && prose(sentence)
}

/// False for junk, headings, menus and product names, they have mostly capital letters.
fn prose(sentence: &str) -> bool {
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

    !JUNK_RE.is_match(sentence)
        && share <= 0.6
        && longest_run < 6
        && (longest_run < 4 || share <= 0.4)
}

/// Share of words that start with a capital letter, numbers don't count.
fn capital_share(words: &[&str]) -> f32 {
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
/// Word endings can differ. Languages without spaces always pass.
fn covers_query(query: &str, text: &str) -> bool {
    let (query, text) = (query.to_lowercase(), text.to_lowercase());
    if query.contains(|c| matches!(c, '\u{0E00}'..='\u{0E7F}' | '\u{2E80}'..='\u{D7AF}')) {
        return true;
    }

    let words = |text| str::split(text, |c: char| !c.is_alphanumeric());
    let stems: Vec<String> = words(&query)
        .filter(|word| word.chars().count() >= 3 && !QUESTION_WORD_RE.is_match(word))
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
