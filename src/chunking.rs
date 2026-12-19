//! Table-aware chunking with exact character offsets.
//!
//! Design choices, in order of importance:
//!
//! 1. Offsets are sacred. Every chunk is a slice of its page text, never
//!    a re-joined reconstruction, so a citation span always contains the
//!    quoted text exactly. This rules out joining sentences with single
//!    spaces, the usual shortcut.
//! 2. Tables stay whole. A table block (pipe-delimited rows, or columns
//!    aligned with runs of spaces) becomes one chunk even when it
//!    exceeds the prose size budget. Splitting a table between rows
//!    strips the header from the data rows and makes retrieved fragments
//!    meaningless. The cost is occasional oversized chunks; retrieval
//!    tolerates that better than headerless rows.
//! 3. Prose splits on sentence boundaries and packs sentences up to a
//!    character budget, with a configurable sentence overlap so a fact
//!    straddling a boundary is retrievable from both sides.

use crate::models::{Chunk, ChunkKind, Page};

fn chars_of(text: &str) -> Vec<char> {
    text.chars().collect()
}

fn slice_chars(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

/// Decide whether a blank-line-separated block is a table. Two shapes
/// count: at least two rows carrying at least two pipe separators each,
/// or at least three rows that each contain a run of two or more spaces
/// between columns (aligned plain-text tables).
pub fn is_table_block(block: &str) -> bool {
    let lines: Vec<&str> = block.lines().filter(|line| !line.trim().is_empty()).collect();
    if lines.len() < 2 {
        return false;
    }
    let pipe_rows = lines
        .iter()
        .filter(|line| line.matches('|').count() >= 2)
        .count();
    if pipe_rows >= 2 && pipe_rows + 1 >= lines.len() {
        return true;
    }
    if lines.len() >= 3 {
        let aligned_rows = lines
            .iter()
            .filter(|line| has_aligned_gap(line.trim()))
            .count();
        if aligned_rows >= 3 && aligned_rows + 1 >= lines.len() {
            return true;
        }
    }
    false
}

fn has_aligned_gap(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ' ' {
            let mut j = i;
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            if j - i >= 2 && i > 0 && j < chars.len() {
                return true;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

/// Blank-line-separated blocks of a page, as character spans.
fn blocks(chars: &[char]) -> Vec<(usize, usize)> {
    let mut result = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < chars.len() {
        // A blank line: newline, optional spaces or tabs, newline.
        if chars[i] == '\n' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if j < chars.len() && chars[j] == '\n' {
                if let Some(block_start) = start.take() {
                    let mut end = i;
                    while end > block_start && chars[end - 1].is_whitespace() {
                        end -= 1;
                    }
                    if end > block_start {
                        result.push((block_start, end));
                    }
                }
                i = j + 1;
                continue;
            }
        }
        if start.is_none() && !chars[i].is_whitespace() {
            start = Some(i);
        }
        i += 1;
    }
    if let Some(block_start) = start {
        let mut end = chars.len();
        while end > block_start && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        if end > block_start {
            result.push((block_start, end));
        }
    }
    result
}

/// Sentence spans inside `text`, offset by `base_offset` so callers can
/// work in page coordinates. A sentence ends at terminal punctuation
/// (plus an optional closing quote or bracket) followed by whitespace
/// and a likely sentence start, or at the end of the text. The rule is
/// deliberately conservative; abbreviations will occasionally split
/// early, which costs a little retrieval quality but never breaks
/// offset integrity.
pub fn sentence_spans(text: &str, base_offset: usize) -> Vec<(usize, usize)> {
    let chars = chars_of(text);
    sentence_spans_chars(&chars, base_offset)
}

fn sentence_spans_chars(chars: &[char], base_offset: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let len = chars.len();
    let mut start = 0;
    while start < len && chars[start].is_whitespace() {
        start += 1;
    }
    let mut i = start;
    while i < len {
        if matches!(chars[i], '.' | '!' | '?') {
            let mut end = i + 1;
            while end < len && matches!(chars[end], '.' | '!' | '?') {
                end += 1;
            }
            while end < len && matches!(chars[end], '"' | '\'' | ')' | ']') {
                end += 1;
            }
            let mut next = end;
            while next < len && chars[next].is_whitespace() {
                next += 1;
            }
            let boundary = next >= len
                || (next > end
                    && (chars[next].is_uppercase()
                        || chars[next].is_ascii_digit()
                        || matches!(chars[next], '"' | '\'' | '(')));
            if boundary && end > start {
                spans.push((base_offset + start, base_offset + end));
                start = next;
                i = next;
                continue;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    if start < len {
        let mut end = len;
        while end > start && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        if end > start {
            spans.push((base_offset + start, base_offset + end));
        }
    }
    spans
}

/// Hard-split an over-long sentence on word boundaries with overlap.
fn split_long_span(
    chars: &[char],
    start: usize,
    end: usize,
    max_chars: usize,
    overlap_chars: usize,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut cursor = start;
    while end - cursor > max_chars {
        let limit = cursor + max_chars;
        let mut cut = limit;
        while cut > cursor && chars[cut] != ' ' {
            cut -= 1;
        }
        if cut <= cursor {
            cut = limit;
        }
        spans.push((cursor, cut));
        cursor = (cut.saturating_sub(overlap_chars)).max(cursor + 1);
        while cursor < cut && chars[cursor] != ' ' {
            cursor += 1;
        }
        if cursor < cut {
            cursor += 1; // step past the space
        }
    }
    if cursor < end {
        spans.push((cursor, end));
    }
    spans
}

/// Chunk one page. `start_index` keeps chunk ids unique per document.
pub fn chunk_page(
    page: &Page,
    doc_id: &str,
    max_chars: usize,
    overlap_sentences: usize,
    start_index: usize,
) -> Vec<Chunk> {
    assert!(max_chars >= 80, "max_chars must be at least 80");
    let chars = chars_of(&page.text);
    let mut chunks: Vec<Chunk> = Vec::new();
    let emit = |chunks: &mut Vec<Chunk>, start: usize, end: usize, kind: ChunkKind| {
        chunks.push(Chunk {
            id: format!("{}-p{}-c{}", doc_id, page.number, start_index + chunks.len()),
            doc_id: doc_id.to_string(),
            page_number: page.number,
            start_char: start,
            end_char: end,
            text: slice_chars(&chars, start, end),
            kind,
        });
    };

    for (block_start, block_end) in blocks(&chars) {
        let block_text = slice_chars(&chars, block_start, block_end);
        if is_table_block(&block_text) {
            emit(&mut chunks, block_start, block_end, ChunkKind::Table);
            continue;
        }
        let block_chars = &chars[block_start..block_end];
        let sentences = sentence_spans_chars(block_chars, block_start);
        let mut index = 0;
        while index < sentences.len() {
            let (first_start, first_end) = sentences[index];
            if first_end - first_start > max_chars {
                for (span_start, span_end) in
                    split_long_span(&chars, first_start, first_end, max_chars, 80)
                {
                    emit(&mut chunks, span_start, span_end, ChunkKind::Prose);
                }
                index += 1;
                continue;
            }
            let mut last = index;
            while last + 1 < sentences.len()
                && sentences[last + 1].1 - first_start <= max_chars
            {
                last += 1;
            }
            emit(&mut chunks, first_start, sentences[last].1, ChunkKind::Prose);
            if last + 1 >= sentences.len() {
                break;
            }
            // Advance, keeping the configured overlap, but always move
            // forward at least one sentence so a large overlap cannot
            // loop forever.
            index = (index + 1).max(last + 1 - overlap_sentences.min(last + 1));
        }
    }
    chunks
}

/// Chunk every page of a document, preserving page order.
pub fn chunk_document(
    pages: &[Page],
    doc_id: &str,
    max_chars: usize,
    overlap_sentences: usize,
) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    for page in pages {
        let page_chunks = chunk_page(page, doc_id, max_chars, overlap_sentences, chunks.len());
        chunks.extend(page_chunks);
    }
    chunks
}
