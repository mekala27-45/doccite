//! Retrieval layer: ranking plus the signals refusal calibration needs.
//!
//! Raw BM25 scores are not comparable across queries, so this layer also
//! computes two normalised signals:
//!
//! - `normalized_score`: chunk score divided by the best score for the
//!   query. Useful for ranking within one query, useless alone for
//!   refusal because the top chunk is always 1.0.
//! - `coverage`: the share of distinct question content terms that
//!   appear somewhere in the retrieved set. This separates answerable
//!   questions from questions about topics the document never mentions,
//!   and it is what the refusal threshold primarily keys on.

use std::collections::HashSet;

use crate::index::{tokenize, Bm25Index};
use crate::models::Chunk;

#[derive(Debug, Clone, PartialEq)]
pub struct ScoredChunk {
    pub chunk: Chunk,
    pub raw_score: f64,
    pub normalized_score: f64,
    pub rank: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RetrievalResult {
    pub question: String,
    pub results: Vec<ScoredChunk>,
    pub query_terms: Vec<String>,
    pub coverage: f64,
}

impl RetrievalResult {
    pub fn top_score(&self) -> f64 {
        self.results.first().map(|r| r.raw_score).unwrap_or(0.0)
    }
}

pub struct Retriever {
    index: Bm25Index,
}

impl Retriever {
    pub fn new(index: Bm25Index) -> Self {
        Retriever { index }
    }

    pub fn index(&self) -> &Bm25Index {
        &self.index
    }

    pub fn retrieve(&self, question: &str, k: usize) -> RetrievalResult {
        let terms = tokenize(question);
        let hits = self.index.search(question, k);
        let best = hits.first().map(|(_, score)| *score).unwrap_or(0.0);
        let results: Vec<ScoredChunk> = hits
            .iter()
            .enumerate()
            .map(|(i, (position, score))| ScoredChunk {
                chunk: self.index.chunks()[*position].clone(),
                raw_score: *score,
                normalized_score: if best > 0.0 { score / best } else { 0.0 },
                rank: i + 1,
            })
            .collect();
        let coverage = coverage(&terms, &results);
        RetrievalResult {
            question: question.to_string(),
            results,
            query_terms: terms,
            coverage,
        }
    }
}

fn coverage(terms: &[String], results: &[ScoredChunk]) -> f64 {
    let distinct: HashSet<&String> = terms.iter().collect();
    if distinct.is_empty() {
        return 0.0;
    }
    let mut found: HashSet<String> = HashSet::new();
    for scored in results {
        found.extend(tokenize(&scored.chunk.text));
    }
    let matched = distinct
        .iter()
        .filter(|term| found.contains(term.as_str()))
        .count();
    matched as f64 / distinct.len() as f64
}
