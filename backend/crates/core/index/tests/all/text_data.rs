//! Tests for embedded text data and text processing globals:
//! tokenizer, synonyms, intent matchers, entity pipeline, domains, spell checker, model files.

use std::sync::LazyLock;

use prieco_core_base::VECTOR_DIM;
use prieco_core_index::{CENTROPOIDS_BIN, Multilingual};
use tantivy::tokenizer::{TokenStream, Tokenizer as _};

static SHARED_TOKENIZER: LazyLock<Multilingual> = LazyLock::new(Multilingual::default);

/* ───────────────────────────── Multilingual tokenizer ───────────────────────────── */

struct Tok {
    text: String,
    from: usize,
    to: usize,
    pos: usize,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut t = SHARED_TOKENIZER.clone();
    let mut stream = t.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        let tok = stream.token();
        out.push(Tok {
            text: tok.text.clone(),
            from: tok.offset_from,
            to: tok.offset_to,
            pos: tok.position,
        });
    }
    out
}

#[test]
fn tokenizer_empty_and_whitespace_produce_no_tokens() {
    assert!(tokens("").is_empty());
    assert!(tokens("   \t\n ").is_empty());
}

#[test]
fn tokenizer_drops_punctuation_and_lowercases() {
    let t = tokens("Hello, World!");
    let words: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(words, vec!["hello", "world"]);
}

#[test]
fn tokenizer_byte_offsets_point_into_original_text() {
    let text = "Hello, World!";
    let t = tokens(text);
    assert_eq!((t[0].from, t[0].to), (0, 5));
    assert_eq!((t[1].from, t[1].to), (7, 12));
    assert_eq!(&text[t[1].from..t[1].to], "World");
}

#[test]
fn tokenizer_positions_are_sequential_over_words_only() {
    let t = tokens("one, two; three... four");
    let pos: Vec<usize> = t.iter().map(|t| t.pos).collect();
    assert_eq!(pos, vec![0, 1, 2, 3]);
}

#[test]
fn tokenizer_offsets_are_valid_for_multibyte_text() {
    for text in [
        "Žltý kôň úpel ďábelské ódy",
        "日本語のテキストです",
        "مرحبا بالعالم",
        "🐴 horse 🐴",
    ] {
        let t = tokens(text);
        assert!(!t.is_empty(), "{}", text);
        for tok in &t {
            assert!(tok.from < tok.to);
            assert!(tok.to <= text.len());
            assert!(text.is_char_boundary(tok.from));
            assert!(text.is_char_boundary(tok.to));
        }
    }
}

#[test]
fn tokenizer_segments_chinese_without_spaces() {
    let t = tokens("我喜欢搜索引擎");
    assert!(
        t.len() >= 2,
        "expected word segmentation, got {} tokens",
        t.len()
    );
}

#[test]
fn tokenizer_clones_share_behaviour() {
    let mut b = SHARED_TOKENIZER.clone();
    let mut s = b.token_stream("Clone works");
    let mut n = 0;
    while s.advance() {
        n += 1;
    }
    assert_eq!(n, 2);
}

#[test]
fn tokenizer_default_and_token_mut_work() {
    let mut tok = SHARED_TOKENIZER.clone();
    let mut stream = tok.token_stream("Rust Search");
    assert!(stream.advance());
    assert_eq!(stream.token().text, "rust");
    stream.token_mut().text.push_str("_lang");
    assert_eq!(stream.token().text, "rust_lang");

    assert!(stream.advance());
    assert_eq!(stream.token().text, "search");
    stream.token_mut().position = 99;
    assert_eq!(stream.token().position, 99);

    assert!(!stream.advance());
}

/* ───────────────────────────── Embedded model files ───────────────────────────── */

#[test]
fn centroids_file_header_matches_vector_dim() {
    assert!(CENTROPOIDS_BIN.len() > 8);
    let n = u32::from_le_bytes(CENTROPOIDS_BIN[0..4].try_into().unwrap()) as usize;
    let dims = u32::from_le_bytes(CENTROPOIDS_BIN[4..8].try_into().unwrap()) as usize;
    assert_eq!(dims, VECTOR_DIM);
    assert!(n > 0);
    assert_eq!(CENTROPOIDS_BIN.len(), 8 + n * dims * 4);
}

#[test]
fn centroids_contain_only_finite_values() {
    for (idx, chunk) in CENTROPOIDS_BIN[8..].as_chunks::<4>().0.iter().enumerate() {
        let v = f32::from_le_bytes(*chunk);
        assert!(
            v.is_finite(),
            "non-finite centroid value at float index {idx}"
        );
    }
}

#[cfg(not(feature = "cuda"))]
mod no_cuda {
    use prieco_core_index::CentroidIndex;

    #[test]
    fn centroid_index_without_cuda_constructs() {
        assert!(CentroidIndex::new(&[]).is_ok());
    }

    #[test]
    fn centroid_index_without_cuda_search_is_error() {
        let idx = CentroidIndex::new(&[]).unwrap();
        let err = idx.search(&[0.0; 384], 4, 10, "", None).unwrap_err();
        assert!(err.to_string().contains("CUDA"));
    }

    #[test]
    fn centroid_index_without_cuda_assigns_nothing() {
        let idx = CentroidIndex::new(&[]).unwrap();
        let out = idx.assign_batch(&[vec![0.0; 384], vec![1.0; 384]]).unwrap();
        assert!(out.is_empty(), "non cuda build cannot assign buckets");
    }
}
