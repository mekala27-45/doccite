//! Core data types shared across the doccite pipeline.
//!
//! The central invariant lives here: a citation is not a page number
//! alone, it is a page number plus a character span, and the text inside
//! that span must match the quoted text exactly. Spans are character
//! offsets (not byte offsets) so they mean the same thing to a human
//! counting characters in a reader and to the audit code.

/// Slice `text` by character offsets. Returns an empty string when the
/// span is out of range, which the audit layer reports as a mismatch.
pub fn char_slice(text: &str, start: usize, end: usize) -> String {
    if start > end {
        return String::new();
    }
    text.chars().skip(start).take(end - start).collect()
}

pub fn char_len(text: &str) -> usize {
    text.chars().count()
}

/// One page of extracted text. `number` is 1-based so it matches what a
/// human sees in a reader.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub number: usize,
    pub text: String,
    pub source: String,
}

impl Page {
    pub fn new(number: usize, text: impl Into<String>) -> Self {
        Page {
            number,
            text: text.into(),
            source: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkKind {
    Prose,
    Table,
}

impl ChunkKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChunkKind::Prose => "prose",
            ChunkKind::Table => "table",
        }
    }
}

/// A retrievable unit of text with a precise location.
/// `page.text[start_char..end_char]` (in characters) always equals
/// `text`. Table chunks are kept intact during chunking because
/// splitting a table destroys row meaning.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub id: String,
    pub doc_id: String,
    pub page_number: usize,
    pub start_char: usize,
    pub end_char: usize,
    pub text: String,
    pub kind: ChunkKind,
}

/// A pointer from one answer claim back to its evidence span.
#[derive(Debug, Clone, PartialEq)]
pub struct Citation {
    pub chunk_id: String,
    pub page_number: usize,
    pub start_char: usize,
    pub end_char: usize,
    pub quoted_text: String,
    pub score: f64,
}

impl Citation {
    pub fn label(&self) -> String {
        format!(
            "[p. {}, chars {}-{}]",
            self.page_number, self.start_char, self.end_char
        )
    }
}

/// One sentence of an answer, bound to exactly one citation.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub text: String,
    pub citation: Citation,
}

/// The result of asking one question against one document.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub question: String,
    pub text: String,
    pub claims: Vec<Claim>,
    pub refused: bool,
    pub refusal_reason: String,
    pub confidence: f64,
    pub top_score: f64,
    pub coverage: f64,
}

impl Answer {
    pub fn refused(question: &str, reason: String, top_score: f64, coverage: f64) -> Self {
        Answer {
            question: question.to_string(),
            text: String::new(),
            claims: Vec::new(),
            refused: true,
            refusal_reason: reason,
            confidence: 0.0,
            top_score,
            coverage,
        }
    }

    pub fn citations(&self) -> Vec<&Citation> {
        self.claims.iter().map(|claim| &claim.citation).collect()
    }
}

/// Verification outcome for a single citation. `status` is "verified"
/// when the page text at the cited span matches the quoted text exactly,
/// "mismatch" when the span holds different text, and "missing_page"
/// when the cited page is not in the document.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRecord {
    pub question: String,
    pub claim_text: String,
    pub chunk_id: String,
    pub page_number: usize,
    pub start_char: usize,
    pub end_char: usize,
    pub quoted_text: String,
    pub found_text: String,
    pub status: String,
    pub score: f64,
}

impl AuditRecord {
    pub fn verified(&self) -> bool {
        self.status == "verified"
    }
}
