use doccite::chunking::chunk_document;
use doccite::index::{tokenize, Bm25Index};
use doccite::ingest::parse_paged_text;
use doccite::retrieve::Retriever;

fn retriever_for(text: &str) -> Retriever {
    let pages = parse_paged_text(text, "test").unwrap();
    let chunks = chunk_document(&pages, "doc", 700, 1);
    Retriever::new(Bm25Index::new(chunks).unwrap())
}

const DOC: &str = "\
--- PAGE 1 ---
The chilled water supply temperature for the cooling coils is maintained at 7 degrees Celsius. Variable speed pumps circulate chilled water through the primary loop.

--- PAGE 2 ---
The uninterruptible power supply batteries provide 12 minutes of runtime at full load. Diesel generators accept the building load within 45 seconds.
";

#[test]
fn tokenize_drops_stopwords_and_stems() {
    let tokens = tokenize("What temperature is maintained for the coils?");
    assert!(tokens.contains(&"temperatur".to_string()));
    assert!(tokens.contains(&"maintain".to_string()));
    assert!(tokens.contains(&"coil".to_string()));
    assert!(!tokens.contains(&"what".to_string()));
    assert!(!tokens.contains(&"the".to_string()));
}

#[test]
fn tokenize_keeps_decimal_numbers_whole() {
    let tokens = tokenize("turbidity below 0.3 NTU and pH 7.2");
    assert!(tokens.contains(&"0.3".to_string()));
    assert!(tokens.contains(&"7.2".to_string()));
}

#[test]
fn stemming_aligns_inflections() {
    assert_eq!(tokenize("receiving"), tokenize("receive"));
    assert_eq!(tokenize("maintained"), tokenize("maintain"));
    assert_eq!(tokenize("releases"), tokenize("release"));
}

#[test]
fn empty_index_is_rejected() {
    assert!(Bm25Index::new(Vec::new()).is_err());
}

#[test]
fn search_ranks_matching_page_first() {
    let retriever = retriever_for(DOC);
    let result = retriever.retrieve("chilled water supply temperature cooling coils", 3);
    assert_eq!(result.results[0].chunk.page_number, 1);
    assert!(result.results[0].raw_score > 0.0);
    assert_eq!(result.results[0].normalized_score, 1.0);
    assert_eq!(result.results[0].rank, 1);
}

#[test]
fn search_with_no_matching_terms_is_empty() {
    let retriever = retriever_for(DOC);
    let result = retriever.retrieve("cafeteria menu friday lunch", 3);
    assert!(result.results.is_empty());
    assert_eq!(result.coverage, 0.0);
    assert_eq!(result.top_score(), 0.0);
}

#[test]
fn coverage_measures_question_term_presence() {
    let retriever = retriever_for(DOC);
    let full = retriever.retrieve("chilled water temperature", 3);
    assert_eq!(full.coverage, 1.0);
    let partial = retriever.retrieve("chilled water cafeteria menu", 3);
    assert!(partial.coverage > 0.0 && partial.coverage < 1.0);
}

#[test]
fn rare_terms_outweigh_common_terms() {
    let retriever = retriever_for(DOC);
    let index = retriever.index();
    // "supply" appears on both pages, "uninterruptible" on one.
    assert!(index.idf("uninterruptibl") > index.idf("supply"));
    assert_eq!(index.idf("nonexistent"), 0.0);
    assert!(index.vocabulary_size() > 10);
    assert_eq!(index.len(), 2);
}

#[test]
fn search_respects_k() {
    let retriever = retriever_for(DOC);
    let result = retriever.retrieve("water supply load", 1);
    assert_eq!(result.results.len(), 1);
}
