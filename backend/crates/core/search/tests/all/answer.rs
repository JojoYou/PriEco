//! Tests for `prieco_core_search::answer` text helpers.

use prieco_core_search::answer::{
    RULES, capital_share, covers_query, page_sentences, page_text, prose, question,
    split_sentences, strip_heading, window,
};

#[test]
fn question_start_words_make_a_question() {
    assert!(question("what is rust", "en"));
    assert!(question("How do magnets work", "en"));
}

#[test]
fn plain_queries_are_not_questions() {
    assert!(!question("rust programming language", "en"));
    assert!(!question("rust what", "en"));
}

#[test]
fn question_marks_make_a_question() {
    assert!(question("rust lang?", "en"));
    assert!(question("  rust lang？ ", "en"));
}

#[test]
fn accents_are_ignored_in_question_words() {
    assert!(question("proč je nebe modré", "cs"));
    assert!(question("proc je nebe modre", "cs"));
}

#[test]
fn unknown_language_uses_all_words() {
    assert!(question("why is the sky blue", "xx"));
    assert!(question("proč je nebe modré", "xx"));
}

#[test]
fn capital_share_counts_only_letters() {
    assert_eq!(capital_share(&["Ab", "cd", "ef"]), 1.0 / 3.0);
    assert_eq!(capital_share(&["1st", "Ab"]), 1.0);
    assert_eq!(capital_share(&[]), 0.0);
}

#[test]
fn plain_sentence_is_prose() {
    assert!(prose(&RULES["en"], "Rust is a fast systems language."));
}

#[test]
fn junk_sentence_is_not_prose() {
    assert!(!prose(&RULES["en"], "We use cookies on this page."));
}

#[test]
fn four_capitalized_words_in_a_row_need_a_lower_share() {
    assert!(!prose(
        &RULES["en"],
        "The New York Times reported on the storm."
    ));
}

#[test]
fn lowercase_word_ends_a_capitalized_run() {
    assert!(prose(
        &RULES["en"],
        "Alpha Beta Gamma and Delta Epsilon Zeta went home quietly yesterday evening."
    ));
}

#[test]
fn numbers_do_not_end_a_capitalized_run() {
    assert!(!prose(
        &RULES["en"],
        "Alpha Beta Gamma 42 Delta Epsilon Zeta were names given to storms in that very busy and long season."
    ));
}

#[test]
fn languages_with_capitalized_nouns_allow_more_capitals() {
    let sentence = "Der Hund und Die Katze am Fluss.";
    assert!(prose(&RULES["de"], sentence));
    assert!(!prose(&RULES["en"], sentence));
}

#[test]
fn covers_query_needs_every_word_of_short_queries() {
    let en = &RULES["en"];
    assert!(covers_query(
        en,
        "rust programming",
        "Rust is a programming language"
    ));
    assert!(!covers_query(en, "rust programming", "Python is a snake"));
}

#[test]
fn covers_query_skips_question_words() {
    assert!(covers_query(&RULES["en"], "how rust", "rust lang"));
}

#[test]
fn covers_query_compares_word_stems() {
    let en = &RULES["en"];
    assert!(covers_query(en, "languages", "language"));
    assert!(!covers_query(en, "languages", "langs"));
    assert!(covers_query(en, "rusty", "rust"));
}

#[test]
fn covers_query_needs_more_than_half_of_long_queries() {
    assert!(covers_query(&RULES["en"], "alpha beta gamma", "alpha beta"));
}

#[test]
fn covers_query_ignores_accents() {
    assert!(covers_query(&RULES["en"], "čeština", "cestina je jazyk"));
}

#[test]
fn covers_query_passes_languages_without_spaces() {
    assert!(covers_query(&RULES["en"], "東京", "abc"));
}

#[test]
fn split_sentences_ends_at_punctuation_before_a_capital() {
    let en = &RULES["en"];
    assert_eq!(
        split_sentences(en, "Rust and Go are fast. It works.", false),
        vec!["Rust and Go are fast.", "It works."]
    );
    assert_eq!(
        split_sentences(en, "Rust is fast. It is safe.", true),
        vec!["Rust is fast.", "It is safe."]
    );
}

#[test]
fn split_sentences_keeps_abbreviations() {
    assert_eq!(
        split_sentences(&RULES["en"], "Dr. Smith is here. He left.", false),
        vec!["Dr. Smith is here.", "He left."]
    );
}

#[test]
fn split_sentences_keeps_unpunctuated_end_unless_cut() {
    let en = &RULES["en"];
    assert_eq!(
        split_sentences(en, "Rust is fast. It is safe", false),
        vec!["Rust is fast.", "It is safe"]
    );
    assert_eq!(
        split_sentences(en, "Rust is fast. It is safe", true),
        vec!["Rust is fast.", "It is…"]
    );
    assert_eq!(
        split_sentences(en, "Rust is fast. It is safe, nice", true),
        vec!["Rust is fast.", "It is safe…"]
    );
}

#[test]
fn split_sentences_cuts_an_end_with_two_dots() {
    assert_eq!(
        split_sentences(&RULES["en"], "Rust is fast. It is safe and more..", true),
        vec!["Rust is fast.", "It is safe and…"]
    );
}

#[test]
fn strip_heading_drops_capitalized_heading() {
    let en = &RULES["en"];
    assert_eq!(
        strip_heading(
            en,
            &["Getting", "Started", "The", "compiler", "is", "fast."]
        )
        .to_vec(),
        vec!["The", "compiler", "is", "fast."]
    );
    assert_eq!(
        strip_heading(
            en,
            &[
                "Getting", "Started", "now", "The", "compiler", "is", "fast."
            ]
        )
        .to_vec(),
        vec!["The", "compiler", "is", "fast."]
    );
}

#[test]
fn strip_heading_keeps_words_after_a_comma() {
    let words = ["Hello", "World,", "The", "compiler", "is", "fast."];
    assert_eq!(strip_heading(&RULES["en"], &words).to_vec(), words.to_vec());
}

#[test]
fn page_sentences_start_at_description_inside_content() {
    assert_eq!(
        page_sentences(
            &RULES["en"],
            "Rust is fast.",
            "Menu Rust is fast. It is safe."
        ),
        vec!["Rust is fast.", "It is safe."]
    );
}

#[test]
fn page_sentences_drop_repeated_and_letterless_sentences() {
    assert_eq!(
        page_sentences(
            &RULES["en"],
            "Rust is safe.",
            "It compiles. It compiles. 2015. Done now."
        ),
        vec!["Rust is safe.", "It compiles.", "Done now."]
    );
}

const S1: &str = "Rust is a fast systems programming language focused on safety.";
const S2: &str = "It was first released in 2015 and is now widely used by developers.";
const S3: &str = "The compiler checks memory safety at compile time without a garbage collector.";

#[test]
fn page_text_joins_prose_about_the_query() {
    assert_eq!(
        page_text(
            &RULES["en"],
            "rust language",
            "Rust",
            &[S1, S2].map(String::from)
        ),
        Some(format!("{} {} ", S1, S2))
    );
}

#[test]
fn page_text_rejects_pages_with_many_questions() {
    let sentences = [S1, S2, S3, "Is it hard to learn?", "Why is it so popular?"].map(String::from);
    assert_eq!(
        page_text(&RULES["en"], "rust language", "Rust", &sentences),
        None
    );
}

#[test]
fn page_text_rejects_pages_not_about_the_query() {
    assert_eq!(
        page_text(
            &RULES["en"],
            "python snakes",
            "Rust",
            &[S1, S2, S3].map(String::from)
        ),
        None
    );
}

#[test]
fn page_text_needs_a_long_enough_sentence_about_the_query() {
    let sentences = [
        "Rust is great.",
        "It was first released in 2015 and is now widely used by many developers around the world.",
        "The compiler checks memory safety at compile time without needing a garbage collector.",
    ]
    .map(String::from);
    assert_eq!(page_text(&RULES["en"], "rust", "Systems", &sentences), None);
}

#[test]
fn window_grows_both_ways_until_shown_chars_are_full() {
    let sentences = vec![format!("{}.", "a".repeat(99)); 7];
    assert_eq!(window(&RULES["en"], &sentences, 3), (1, 5));
}

#[test]
fn window_takes_neighbour_heading_but_stops_at_junk() {
    let sentences = [
        "the river flows past the old mill.",
        "Getting Started With Rust Today",
        "the compiler checks every borrow.",
        "we use cookies here.",
        "the end is near.",
    ]
    .map(String::from);
    assert_eq!(window(&RULES["en"], &sentences, 2), (0, 2));
}

#[test]
fn window_reaches_both_ends() {
    assert_eq!(
        window(&RULES["en"], &["a.", "b.", "c."].map(String::from), 1),
        (0, 2)
    );
}

#[test]
fn window_skips_junk_that_is_not_a_neighbour() {
    let sentences = ["we sell things.", "the river flows.", "the mill turns."].map(String::from);
    assert_eq!(window(&RULES["en"], &sentences, 2), (1, 2));
}
