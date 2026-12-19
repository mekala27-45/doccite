//! Answer composition with per-claim citations and calibrated refusal.
//!
//! The default adapter is extractive: every claim in the answer is a
//! sentence copied verbatim from the document, bound to the exact
//! character span it came from. Extractive answers read less fluently
//! than generated prose, but they cannot invent a figure, and every
//! claim is trivially auditable. That trade is the right default for
//! analysts who must defend a number.
//!
//! A hosted language model can plug in through the `ModelAdapter`
//! trait. The contract is strict: an adapter receives retrieved
//! evidence and must return claims each carrying a citation span. The
//! engine verifies every span against the page text and drops claims
//! that fail, so a model that fabricates a citation loses that claim
//! instead of publishing it.

use std::collections::{HashMap, HashSet};

use crate::chunking::sentence_spans;
use crate::index::{tokenize, Bm25Index};
use crate::models::{char_slice, Answer, ChunkKind, Citation, Claim, Page};
use crate::retrieve::{RetrievalResult, Retriever};

/// Thresholds below which the engine refuses instead of guessing.
///
/// `min_coverage` is the primary gate: the share of question content
/// terms that must appear in the retrieved evidence. `min_top_score`
/// guards the case where coverage looks fine on common words but the
/// lexical match is still weak. `min_claim_support` requires the best
/// single sentence to cover a minimum share of the question terms, so
/// an answer is never assembled from sentences that each mention one
/// word. Defaults come from the threshold sweep in the evaluation
/// suite; see the README evaluation section for the numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefusalPolicy {
    pub min_coverage: f64,
    pub min_top_score: f64,
    pub min_claim_support: f64,
}

impl Default for RefusalPolicy {
    fn default() -> Self {
        RefusalPolicy {
            min_coverage: 0.65,
            min_top_score: 1.0,
            min_claim_support: 0.30,
        }
    }
}

/// Interface for answer composition backends. Implementations receive
/// the question, the retrieval result, and the page texts, and return
/// claims with citations. Returning an empty vector is a valid way to
/// decline; the engine turns that into a refusal.
pub trait ModelAdapter {
    fn compose(
        &self,
        question: &str,
        retrieval: &RetrievalResult,
        pages: &HashMap<usize, Page>,
    ) -> Vec<Claim>;
}

/// Deterministic extractive composer; the offline default. Candidate
/// sentences from the top chunks are scored by idf-weighted overlap
/// with the question terms. The best sentences, up to `max_claims`,
/// become claims, deduplicated by span so overlapping chunks cannot
/// repeat the same sentence.
pub struct ExtractiveAdapter {
    idf: HashMap<String, f64>,
    max_claims: usize,
    min_sentence_support: f64,
}

impl ExtractiveAdapter {
    pub fn new(index: &Bm25Index) -> Self {
        ExtractiveAdapter {
            idf: index.idf_map(),
            max_claims: 3,
            min_sentence_support: 0.20,
        }
    }

    pub fn with_limits(index: &Bm25Index, max_claims: usize, min_sentence_support: f64) -> Self {
        ExtractiveAdapter {
            idf: index.idf_map(),
            max_claims,
            min_sentence_support,
        }
    }

    fn support(&self, text: &str, terms: &HashSet<String>) -> (f64, f64) {
        let present: HashSet<String> = tokenize(text).into_iter().collect();
        let matched: Vec<&String> = terms.intersection(&present).collect();
        let support = if terms.is_empty() {
            0.0
        } else {
            matched.len() as f64 / terms.len() as f64
        };
        let weight: f64 = matched
            .iter()
            .map(|term| self.idf.get(term.as_str()).copied().unwrap_or(0.0))
            .sum();
        (support, weight)
    }
}

/// Line spans inside a table chunk, in page coordinates. A whole table
/// is rarely a claim; offering each row lets a figure inside a table be
/// cited with its exact span.
fn line_spans(text: &str, base_offset: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut position = 0usize;
    for line in text.split('\n') {
        let line_chars = line.chars().count();
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            let leading = line.chars().take_while(|c| c.is_whitespace()).count();
            let start = position + leading;
            spans.push((
                base_offset + start,
                base_offset + start + trimmed.chars().count(),
            ));
        }
        position += line_chars + 1;
    }
    spans
}

impl ModelAdapter for ExtractiveAdapter {
    fn compose(
        &self,
        question: &str,
        retrieval: &RetrievalResult,
        pages: &HashMap<usize, Page>,
    ) -> Vec<Claim> {
        let terms: HashSet<String> = tokenize(question).into_iter().collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let mut candidates: Vec<(f64, Claim)> = Vec::new();
        let mut seen_spans: HashSet<(usize, usize, usize)> = HashSet::new();
        for scored in &retrieval.results {
            let chunk = &scored.chunk;
            let spans = if chunk.kind == ChunkKind::Table {
                line_spans(&chunk.text, chunk.start_char)
            } else {
                sentence_spans(&chunk.text, chunk.start_char)
            };
            for (start, end) in spans {
                if !seen_spans.insert((chunk.page_number, start, end)) {
                    continue;
                }
                let page = match pages.get(&chunk.page_number) {
                    Some(page) => page,
                    None => continue,
                };
                let text = char_slice(&page.text, start, end);
                let (support, weight) = self.support(&text, &terms);
                if support < self.min_sentence_support {
                    continue;
                }
                candidates.push((
                    weight,
                    Claim {
                        text: text.clone(),
                        citation: Citation {
                            chunk_id: chunk.id.clone(),
                            page_number: chunk.page_number,
                            start_char: start,
                            end_char: end,
                            quoted_text: text,
                            score: (weight * 10000.0).round() / 10000.0,
                        },
                    },
                ));
            }
        }
        candidates.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.citation.page_number.cmp(&b.1.citation.page_number))
                .then_with(|| a.1.citation.start_char.cmp(&b.1.citation.start_char))
        });
        let mut chosen: Vec<Claim> = Vec::new();
        let mut chosen_texts: HashSet<String> = HashSet::new();
        for (_, claim) in candidates {
            if !chosen_texts.insert(claim.text.clone()) {
                continue;
            }
            chosen.push(claim);
            if chosen.len() >= self.max_claims {
                break;
            }
        }
        // Present claims in document order; ranking order reads as a
        // jumble.
        chosen.sort_by(|a, b| {
            a.citation
                .page_number
                .cmp(&b.citation.page_number)
                .then_with(|| a.citation.start_char.cmp(&b.citation.start_char))
        });
        chosen
    }
}

/// Question answering over one indexed document.
pub struct AnswerEngine {
    retriever: Retriever,
    pages: HashMap<usize, Page>,
    adapter: Box<dyn ModelAdapter>,
    policy: RefusalPolicy,
}

impl AnswerEngine {
    pub fn new(retriever: Retriever, pages: Vec<Page>) -> Self {
        let adapter = Box::new(ExtractiveAdapter::new(retriever.index()));
        AnswerEngine {
            retriever,
            pages: pages.into_iter().map(|p| (p.number, p)).collect(),
            adapter,
            policy: RefusalPolicy::default(),
        }
    }

    pub fn with_adapter(
        retriever: Retriever,
        pages: Vec<Page>,
        adapter: Box<dyn ModelAdapter>,
        policy: RefusalPolicy,
    ) -> Self {
        AnswerEngine {
            retriever,
            pages: pages.into_iter().map(|p| (p.number, p)).collect(),
            adapter,
            policy,
        }
    }

    pub fn retriever(&self) -> &Retriever {
        &self.retriever
    }

    pub fn policy(&self) -> RefusalPolicy {
        self.policy
    }

    pub fn ask(&self, question: &str) -> Answer {
        self.ask_with_policy(question, self.policy, 5)
    }

    pub fn ask_with_policy(&self, question: &str, policy: RefusalPolicy, k: usize) -> Answer {
        let retrieval = self.retriever.retrieve(question, k);
        if let Some(reason) = refusal_reason(&retrieval, &policy) {
            return Answer::refused(question, reason, retrieval.top_score(), retrieval.coverage);
        }
        let claims: Vec<Claim> = self
            .adapter
            .compose(question, &retrieval, &self.pages)
            .into_iter()
            .filter(|claim| self.span_is_exact(claim))
            .collect();
        if claims.is_empty() {
            return Answer::refused(
                question,
                "no sentence in the retrieved evidence supports an answer to this question"
                    .to_string(),
                retrieval.top_score(),
                retrieval.coverage,
            );
        }
        let best_support = best_claim_support(question, &claims);
        if best_support < policy.min_claim_support {
            return Answer::refused(
                question,
                format!(
                    "best supporting sentence covers {:.0}% of the question terms, \
                     below the {:.0}% support threshold",
                    best_support * 100.0,
                    policy.min_claim_support * 100.0
                ),
                retrieval.top_score(),
                retrieval.coverage,
            );
        }
        let text = claims
            .iter()
            .map(|claim| format!("{} {}", claim.text, claim.citation.label()))
            .collect::<Vec<_>>()
            .join(" ");
        let confidence = (0.5 * retrieval.coverage + 0.5 * best_support).min(1.0);
        Answer {
            question: question.to_string(),
            text,
            claims,
            refused: false,
            refusal_reason: String::new(),
            confidence: (confidence * 10000.0).round() / 10000.0,
            top_score: retrieval.top_score(),
            coverage: retrieval.coverage,
        }
    }

    fn span_is_exact(&self, claim: &Claim) -> bool {
        match self.pages.get(&claim.citation.page_number) {
            Some(page) => {
                char_slice(&page.text, claim.citation.start_char, claim.citation.end_char)
                    == claim.citation.quoted_text
            }
            None => false,
        }
    }
}

fn refusal_reason(retrieval: &RetrievalResult, policy: &RefusalPolicy) -> Option<String> {
    if retrieval.query_terms.is_empty() {
        return Some("the question contains no searchable terms".to_string());
    }
    if retrieval.results.is_empty() {
        return Some("no passage in the document matches the question terms".to_string());
    }
    if retrieval.coverage < policy.min_coverage {
        return Some(format!(
            "only {:.0}% of the question terms appear in the retrieved evidence, \
             below the {:.0}% coverage threshold; the document likely does not \
             cover this topic",
            retrieval.coverage * 100.0,
            policy.min_coverage * 100.0
        ));
    }
    if retrieval.top_score() < policy.min_top_score {
        return Some(format!(
            "best retrieval score {:.2} is below the {:.2} threshold; evidence \
             is too weak to answer from",
            retrieval.top_score(),
            policy.min_top_score
        ));
    }
    None
}

fn best_claim_support(question: &str, claims: &[Claim]) -> f64 {
    let terms: HashSet<String> = tokenize(question).into_iter().collect();
    if terms.is_empty() {
        return 0.0;
    }
    claims
        .iter()
        .map(|claim| {
            let present: HashSet<String> = tokenize(&claim.text).into_iter().collect();
            terms.intersection(&present).count() as f64 / terms.len() as f64
        })
        .fold(0.0, f64::max)
}
