use std::collections::HashMap;

use doccite::answer::{AnswerEngine, ModelAdapter, RefusalPolicy};
use doccite::audit::{audit_answer, audit_csv, audit_json, audit_summary};
use doccite::chunking::chunk_document;
use doccite::index::Bm25Index;
use doccite::ingest::parse_paged_text;
use doccite::models::{char_slice, Citation, Claim, Page};
use doccite::retrieve::{RetrievalResult, Retriever};

const DOC: &str = "\
--- PAGE 1 ---
The chilled water supply temperature for the cooling coils is maintained at 7 degrees Celsius. Variable speed pumps circulate chilled water through the primary loop.

--- PAGE 2 ---
The table lists warning and critical thresholds for hall conditions.

Metric | Warning | Critical
Supply air temperature | 24 C | 27 C
Relative humidity | 60 percent | 70 percent

Power usage effectiveness is measured monthly against a target of 1.35.
";

fn engine() -> (AnswerEngine, Vec<Page>) {
    let pages = parse_paged_text(DOC, "test").unwrap();
    let chunks = chunk_document(&pages, "doc", 700, 1);
    let index = Bm25Index::new(chunks).unwrap();
    (AnswerEngine::new(Retriever::new(index), pages.clone()), pages)
}

#[test]
fn answers_with_page_and_span_citations() {
    let (engine, pages) = engine();
    let answer = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    assert!(!answer.refused, "refused: {}", answer.refusal_reason);
    assert!(answer.text.contains("7 degrees Celsius"));
    assert!(answer.text.contains("[p. 1, chars"));
    let claim = &answer.claims[0];
    let page = &pages[claim.citation.page_number - 1];
    assert_eq!(
        char_slice(&page.text, claim.citation.start_char, claim.citation.end_char),
        claim.citation.quoted_text
    );
}

#[test]
fn refuses_off_topic_question_with_reason() {
    let (engine, _) = engine();
    let answer = engine.ask("What is the cafeteria menu for Fridays in the office building?");
    assert!(answer.refused);
    assert!(!answer.refusal_reason.is_empty());
    assert!(answer.claims.is_empty());
}

#[test]
fn refuses_question_with_no_searchable_terms() {
    let (engine, _) = engine();
    let answer = engine.ask("What is it?");
    assert!(answer.refused);
}

#[test]
fn table_row_can_be_cited() {
    let (engine, pages) = engine();
    let answer = engine.ask("What is the critical threshold for supply air temperature in the table?");
    assert!(!answer.refused, "refused: {}", answer.refusal_reason);
    assert!(
        answer.claims.iter().any(|claim| claim.text.contains("27 C")),
        "claims: {:?}",
        answer.claims.iter().map(|c| &c.text).collect::<Vec<_>>()
    );
    for record in audit_answer(&answer, &pages) {
        assert!(record.verified());
    }
}

#[test]
fn stricter_policy_refuses_more() {
    let (engine, _) = engine();
    let question = "What chilled water supply temperature is maintained for the cooling coils?";
    let strict = RefusalPolicy {
        min_coverage: 1.01,
        ..RefusalPolicy::default()
    };
    assert!(engine.ask_with_policy(question, strict, 5).refused);
    assert!(!engine.ask(question).refused);
}

#[test]
fn audit_verifies_every_citation() {
    let (engine, pages) = engine();
    let answer = engine.ask("What power usage effectiveness target is measured monthly?");
    assert!(!answer.refused);
    let records = audit_answer(&answer, &pages);
    let summary = audit_summary(&records);
    assert_eq!(summary.citation_precision, 1.0);
    assert_eq!(summary.verified, summary.total_citations);
    assert!(summary.total_citations >= 1);
}

#[test]
fn audit_flags_tampered_span() {
    let (engine, pages) = engine();
    let mut answer = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    answer.claims[0].citation.quoted_text = "invented figure".to_string();
    let records = audit_answer(&answer, &pages);
    assert_eq!(records[0].status, "mismatch");
    assert!(audit_summary(&records).citation_precision < 1.0);
}

#[test]
fn audit_flags_missing_page() {
    let (engine, pages) = engine();
    let mut answer = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    answer.claims[0].citation.page_number = 99;
    let records = audit_answer(&answer, &pages);
    assert_eq!(records[0].status, "missing_page");
}

#[test]
fn audit_json_and_csv_carry_span_fields() {
    let (engine, pages) = engine();
    let answer = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    let records = audit_answer(&answer, &pages);
    let json = audit_json(&records, Some(&answer));
    assert!(json.contains("\"citation_precision\": 1.0000"));
    assert!(json.contains("\"start_char\""));
    assert!(json.contains("\"status\": \"verified\""));
    let csv = audit_csv(&records);
    assert!(csv.starts_with("question,claim_text,chunk_id"));
    assert!(csv.contains("verified"));
}

/// An adapter that fabricates a citation. The engine must drop the
/// claim rather than publish it, which turns the answer into a refusal.
struct FabricatingAdapter;

impl ModelAdapter for FabricatingAdapter {
    fn compose(
        &self,
        _question: &str,
        _retrieval: &RetrievalResult,
        _pages: &HashMap<usize, Page>,
    ) -> Vec<Claim> {
        vec![Claim {
            text: "The temperature is 99 degrees.".to_string(),
            citation: Citation {
                chunk_id: "made-up".to_string(),
                page_number: 1,
                start_char: 0,
                end_char: 10,
                quoted_text: "not in doc".to_string(),
                score: 1.0,
            },
        }]
    }
}

#[test]
fn fabricated_citations_are_dropped_by_engine() {
    let pages = parse_paged_text(DOC, "test").unwrap();
    let chunks = chunk_document(&pages, "doc", 700, 1);
    let index = Bm25Index::new(chunks).unwrap();
    let engine = AnswerEngine::with_adapter(
        Retriever::new(index),
        pages,
        Box::new(FabricatingAdapter),
        RefusalPolicy::default(),
    );
    let answer = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    assert!(answer.refused);
    assert!(answer.claims.is_empty());
}
