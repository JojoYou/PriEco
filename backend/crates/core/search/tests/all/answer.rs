//! Tests for `prieco_core_search::answer::question`.

use prieco_core_search::answer::question;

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
