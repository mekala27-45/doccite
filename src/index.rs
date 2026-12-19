//! A BM25 inverted index written from scratch.
//!
//! Why lexical retrieval for the offline core: it is deterministic,
//! needs no downloaded weights, runs anywhere, and its scores are easy
//! to reason about when calibrating refusal thresholds. The tradeoff is
//! real: BM25 cannot match a paraphrase that shares no vocabulary with
//! the source text. The retriever interface is narrow on purpose, so a
//! dense embedding index can replace this type later without touching
//! answering or audit code, as long as it returns chunks with scores.

use std::collections::{HashMap, HashSet};

use crate::models::Chunk;

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "does", "for", "from", "how", "in",
    "into", "is", "it", "its", "of", "on", "or", "that", "the", "their", "then", "there",
    "these", "this", "to", "was", "what", "when", "where", "which", "who", "why", "will",
    "with", "within", "without",
];

fn is_stopword(token: &str) -> bool {
    STOPWORDS.contains(&token)
}

/// Light suffix stripping so "maintained" in a document matches
/// "maintain" in a question. This is not a stemmer; it only removes the
/// most common English inflections, applied identically to documents
/// and queries so both sides land on the same form.
fn stem(token: &str) -> String {
    let mut word = token.to_string();
    if word.len() > 6 && word.ends_with("ing") {
        word.truncate(word.len() - 3);
    } else if word.len() > 5 && word.ends_with("ed") {
        word.truncate(word.len() - 2);
    } else if word.len() > 4 && word.ends_with("ies") {
        word.truncate(word.len() - 3);
        word.push('y');
    } else if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") {
        word.truncate(word.len() - 1);
    }
    // Dropping a trailing e aligns "receive" with "receiving" (which
    // loses "ing" above) and "release" with "releases".
    if word.len() > 4 && word.ends_with('e') {
        word.truncate(word.len() - 1);
    }
    word
}

/// Lowercase alphanumeric tokens, stopwords removed, lightly stemmed.
/// Numbers keep an optional decimal part so values like 4.5 stay one
/// token; analysts ask about exact figures often enough that this
/// matters.
pub fn tokenize(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
            i += 1;
        } else if ch == '.'
            && !current.is_empty()
            && current.chars().all(|c| c.is_ascii_digit())
            && i + 1 < chars.len()
            && chars[i + 1].is_ascii_digit()
        {
            current.push('.');
            i += 1;
        } else {
            if !current.is_empty() {
                if !is_stopword(&current) {
                    tokens.push(stem(&current));
                }
                current.clear();
            }
            i += 1;
        }
    }
    if !current.is_empty() && !is_stopword(&current) {
        tokens.push(stem(&current));
    }
    tokens
}

/// Okapi BM25 over a fixed list of chunks. Parameters follow the usual
/// defaults (k1 = 1.5, b = 0.75). Table chunks tend to be long and
/// term-dense; length normalisation (b) keeps them from dominating
/// every query that shares a column header word.
pub struct Bm25Index {
    chunks: Vec<Chunk>,
    term_freqs: Vec<HashMap<String, usize>>,
    doc_lengths: Vec<usize>,
    postings: HashMap<String, Vec<usize>>,
    idf: HashMap<String, f64>,
    average_length: f64,
    k1: f64,
    b: f64,
}

impl Bm25Index {
    pub fn new(chunks: Vec<Chunk>) -> Result<Bm25Index, String> {
        Self::with_params(chunks, 1.5, 0.75)
    }

    pub fn with_params(chunks: Vec<Chunk>, k1: f64, b: f64) -> Result<Bm25Index, String> {
        if chunks.is_empty() {
            return Err("cannot index an empty chunk list".to_string());
        }
        let mut term_freqs = Vec::with_capacity(chunks.len());
        let mut doc_lengths = Vec::with_capacity(chunks.len());
        let mut postings: HashMap<String, Vec<usize>> = HashMap::new();
        let mut document_frequency: HashMap<String, usize> = HashMap::new();
        for (position, chunk) in chunks.iter().enumerate() {
            let tokens = tokenize(&chunk.text);
            doc_lengths.push(tokens.len());
            let mut counts: HashMap<String, usize> = HashMap::new();
            for token in tokens {
                *counts.entry(token).or_insert(0) += 1;
            }
            for term in counts.keys() {
                *document_frequency.entry(term.clone()).or_insert(0) += 1;
                postings.entry(term.clone()).or_default().push(position);
            }
            term_freqs.push(counts);
        }
        let total_length: usize = doc_lengths.iter().sum();
        let average_length = if total_length == 0 {
            1.0
        } else {
            total_length as f64 / chunks.len() as f64
        };
        let count = chunks.len() as f64;
        // Robertson idf with the +1 guard so common terms never go
        // negative.
        let idf = document_frequency
            .iter()
            .map(|(term, &freq)| {
                let freq = freq as f64;
                (
                    term.clone(),
                    (1.0 + (count - freq + 0.5) / (freq + 0.5)).ln(),
                )
            })
            .collect();
        Ok(Bm25Index {
            chunks,
            term_freqs,
            doc_lengths,
            postings,
            idf,
            average_length,
            k1,
            b,
        })
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    pub fn idf(&self, term: &str) -> f64 {
        self.idf.get(term).copied().unwrap_or(0.0)
    }

    pub fn idf_map(&self) -> HashMap<String, f64> {
        self.idf.clone()
    }

    pub fn vocabulary_size(&self) -> usize {
        self.idf.len()
    }

    pub fn score(&self, query_terms: &[String], position: usize) -> f64 {
        let counts = &self.term_freqs[position];
        let length = self.doc_lengths[position] as f64;
        let norm = 1.0 - self.b + self.b * (length / self.average_length);
        let mut total = 0.0;
        for term in query_terms {
            if let Some(&freq) = counts.get(term) {
                let freq = freq as f64;
                total += self.idf(term) * (freq * (self.k1 + 1.0) / (freq + self.k1 * norm));
            }
        }
        total
    }

    /// Top `k` chunks with positive scores, best first, as
    /// `(chunk_index, score)` pairs. Ties break on chunk id so results
    /// are reproducible run to run.
    pub fn search(&self, query: &str, k: usize) -> Vec<(usize, f64)> {
        let terms = tokenize(query);
        if terms.is_empty() || k == 0 {
            return Vec::new();
        }
        let distinct: HashSet<&String> = terms.iter().collect();
        let mut candidates: HashSet<usize> = HashSet::new();
        for term in distinct {
            if let Some(positions) = self.postings.get(term) {
                candidates.extend(positions.iter().copied());
            }
        }
        let mut scored: Vec<(usize, f64)> = candidates
            .into_iter()
            .map(|position| (position, self.score(&terms, position)))
            .filter(|(_, score)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| self.chunks[a.0].id.cmp(&self.chunks[b.0].id))
        });
        scored.truncate(k);
        scored
    }
}
