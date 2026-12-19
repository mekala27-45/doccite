//! Document ingestion: plain text with page markers, and a minimal
//! portable document format text extractor on the standard library.
//!
//! Two input shapes are supported:
//!
//! 1. A simple text format where pages are separated by marker lines such
//!    as `--- PAGE 3 ---` (form feed characters also split pages). This
//!    is the format of the bundled example and the evaluation corpus, and
//!    a convenient interchange format when an upstream extractor already
//!    produced per-page text.
//!
//! 2. Portable document format files. The extractor scans content
//!    streams, inflates FlateDecode streams with the inflater in
//!    `crate::inflate`, and pulls text out of the Tj, TJ, and quote
//!    text-showing operators. It is intentionally small: it handles the
//!    common case of embedded, extractable text and fails with a clear
//!    error on anything else. It does not handle encrypted files,
//!    scanned images, custom font encodings without a ToUnicode map, or
//!    multi-column reading order. Those need a full extraction engine,
//!    and pretending otherwise would produce silently wrong citations,
//!    which is worse than a clear error.

use std::fmt;
use std::path::Path;

use crate::inflate::inflate_zlib;
use crate::models::Page;

#[derive(Debug, Clone, PartialEq)]
pub struct IngestError(pub String);

impl fmt::Display for IngestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for IngestError {}

fn page_marker_number(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix("---")?.strip_suffix("---")?.trim();
    let rest = inner
        .strip_prefix("PAGE")
        .or_else(|| inner.strip_prefix("page"))
        .or_else(|| inner.strip_prefix("Page"))?;
    rest.trim().parse::<usize>().ok()
}

/// Parse the page-marker text format into pages. Text before the first
/// marker becomes page 1 when non-empty. A document with no markers is a
/// single page.
pub fn parse_paged_text(text: &str, source: &str) -> Result<Vec<Page>, IngestError> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut pages: Vec<Page> = Vec::new();
    let mut current_number: Option<usize> = None;
    let mut current_lines: Vec<String> = Vec::new();

    fn flush(
        pages: &mut Vec<Page>,
        current_number: Option<usize>,
        lines: &mut Vec<String>,
        source: &str,
    ) {
        let body = lines.join("\n");
        let body = body.trim_matches('\n').to_string();
        match current_number {
            Some(number) => pages.push(Page {
                number,
                text: body,
                source: source.to_string(),
            }),
            None => {
                if !body.trim().is_empty() {
                    pages.push(Page {
                        number: pages.len() + 1,
                        text: body,
                        source: source.to_string(),
                    });
                }
            }
        }
        lines.clear();
    }

    for raw_line in normalized.split('\n') {
        let segments: Vec<&str> = raw_line.split('\u{000C}').collect();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                flush(&mut pages, current_number, &mut current_lines, source);
                current_number = Some(pages.last().map(|p| p.number + 1).unwrap_or(1));
            }
            if let Some(number) = page_marker_number(segment) {
                flush(&mut pages, current_number, &mut current_lines, source);
                current_number = Some(number);
            } else {
                current_lines.push(segment.to_string());
            }
        }
    }
    flush(&mut pages, current_number, &mut current_lines, source);

    if pages.is_empty() {
        return Err(IngestError("document contains no text".to_string()));
    }
    Ok(pages)
}

// ---------------------------------------------------------------------
// Minimal portable document format text extraction
// ---------------------------------------------------------------------

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() - needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len())
        .find(|&i| &haystack[i..i + needle.len()] == needle)
}

/// Yield the raw bytes of each stream object, in file order.
fn stream_bodies(data: &[u8]) -> Vec<&[u8]> {
    let mut bodies = Vec::new();
    let mut cursor = 0;
    while let Some(found) = find_subslice(data, b"stream", cursor) {
        // Skip the "stream" inside "endstream".
        if found >= 3 && &data[found - 3..found] == b"end" {
            cursor = found + 6;
            continue;
        }
        let mut start = found + 6;
        if data[start..].starts_with(b"\r\n") {
            start += 2;
        } else if data.get(start) == Some(&b'\n') || data.get(start) == Some(&b'\r') {
            start += 1;
        } else {
            cursor = found + 6;
            continue;
        }
        match find_subslice(data, b"endstream", start) {
            Some(end) => {
                let mut body_end = end;
                while body_end > start
                    && (data[body_end - 1] == b'\n' || data[body_end - 1] == b'\r')
                {
                    body_end -= 1;
                }
                bodies.push(&data[start..body_end]);
                cursor = end + 9;
            }
            None => break,
        }
    }
    bodies
}

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Word(String),
    OpenArray,
    CloseArray,
    Other,
}

/// Decode the bytes of one literal string body (without parentheses),
/// resolving backslash escapes. Bytes map through Latin-1, which matches
/// the WinAnsi encoding most simple producers emit; a UTF-16BE byte order
/// mark is honoured when present.
fn decode_literal_bytes(raw: &[u8]) -> String {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 1 < raw.len() {
            let next = raw[i + 1];
            match next {
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'b' => {
                    out.push(8);
                    i += 2;
                }
                b'f' => {
                    out.push(12);
                    i += 2;
                }
                b'(' | b')' | b'\\' => {
                    out.push(next);
                    i += 2;
                }
                b'0'..=b'7' => {
                    let mut value: u32 = 0;
                    let mut j = i + 1;
                    while j < raw.len() && j < i + 4 && (b'0'..=b'7').contains(&raw[j]) {
                        value = value * 8 + (raw[j] - b'0') as u32;
                        j += 1;
                    }
                    out.push((value & 0xFF) as u8);
                    i = j;
                }
                b'\n' => i += 2,
                b'\r' => {
                    i += 2;
                    if i < raw.len() && raw[i] == b'\n' {
                        i += 1;
                    }
                }
                other => {
                    out.push(other);
                    i += 2;
                }
            }
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    if out.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = out[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    out.iter().map(|&byte| byte as char).collect()
}

fn tokenize_stream(stream: &[u8]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < stream.len() {
        match stream[i] {
            b'(' => {
                // Literal string with balanced nested parentheses.
                let mut depth = 1i32;
                let mut j = i + 1;
                while j < stream.len() && depth > 0 {
                    match stream[j] {
                        b'\\' => j += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                let end = if depth == 0 { j - 1 } else { stream.len() };
                tokens.push(Token::Text(decode_literal_bytes(&stream[i + 1..end])));
                i = j;
            }
            b'[' => {
                tokens.push(Token::OpenArray);
                i += 1;
            }
            b']' => {
                tokens.push(Token::CloseArray);
                i += 1;
            }
            b'\'' | b'"' => {
                tokens.push(Token::Word((stream[i] as char).to_string()));
                i += 1;
            }
            byte if byte.is_ascii_alphabetic() || byte == b'*' => {
                let mut j = i;
                while j < stream.len()
                    && (stream[j].is_ascii_alphanumeric() || stream[j] == b'*')
                {
                    j += 1;
                }
                tokens.push(Token::Word(
                    String::from_utf8_lossy(&stream[i..j]).into_owned(),
                ));
                i = j;
            }
            byte if byte.is_ascii_whitespace() => i += 1,
            _ => {
                tokens.push(Token::Other);
                i += 1;
            }
        }
    }
    tokens
}

fn extract_stream_text(stream: &[u8]) -> String {
    let tokens = tokenize_stream(stream);
    let mut pieces: Vec<String> = Vec::new();
    let mut pending_text: Option<String> = None;
    let mut array_text: Option<Vec<String>> = None;
    for token in tokens {
        match token {
            Token::OpenArray => array_text = Some(Vec::new()),
            Token::CloseArray => {}
            Token::Text(text) => {
                if let Some(parts) = array_text.as_mut() {
                    parts.push(text);
                } else {
                    pending_text = Some(text);
                }
            }
            Token::Word(word) => match word.as_str() {
                "Tj" | "'" | "\"" => {
                    if let Some(text) = pending_text.take() {
                        pieces.push(text);
                    }
                    if word != "Tj" {
                        pieces.push("\n".to_string());
                    }
                }
                "TJ" => {
                    if let Some(parts) = array_text.take() {
                        // Large negative kerning adjustments mark word gaps
                        // in many producers, but without layout data a gap
                        // cannot be told from tight kerning, so parts join
                        // directly and rely on spaces producers embed.
                        pieces.push(parts.concat());
                    }
                }
                "T*" | "Td" | "TD" | "ET" => pieces.push("\n".to_string()),
                _ => {}
            },
            Token::Other => {}
        }
    }
    let text = pieces.concat();
    let mut collapsed = String::new();
    let mut blank_run = 0;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                collapsed.push('\n');
            }
        } else {
            blank_run = 0;
            collapsed.push_str(line);
            collapsed.push('\n');
        }
    }
    collapsed.trim_matches('\n').to_string()
}

/// Extract per-stream text pages from portable document format bytes.
/// Each content stream that yields text becomes one page, in file order.
/// For the common one-stream-per-page layout this matches real
/// pagination; files that merge or split page content across streams
/// paginate approximately, a documented limit of this extractor.
pub fn extract_pdf_pages(data: &[u8], source: &str) -> Result<Vec<Page>, IngestError> {
    if !data.starts_with(b"%PDF") {
        return Err(IngestError(
            "file does not start with a portable document format header".to_string(),
        ));
    }
    if find_subslice(data, b"/Encrypt", 0).is_some() {
        return Err(IngestError(
            "encrypted documents are not supported".to_string(),
        ));
    }
    let mut pages = Vec::new();
    let mut compressed_failures = 0usize;
    for body in stream_bodies(data) {
        let stream: Vec<u8> = match inflate_zlib(body) {
            Ok(inflated) => inflated,
            Err(_) => {
                // Either an uncompressed stream or a filter we do not
                // support. Try the raw bytes; they only yield text when
                // they really hold text operators.
                if body.starts_with(&[0x78]) {
                    compressed_failures += 1;
                }
                body.to_vec()
            }
        };
        let text = extract_stream_text(&stream);
        if !text.trim().is_empty() {
            pages.push(Page {
                number: pages.len() + 1,
                text,
                source: source.to_string(),
            });
        }
    }
    if pages.is_empty() {
        let hint = if compressed_failures > 0 {
            "compressed streams could not be inflated"
        } else {
            "the document may be scanned images or use an unsupported encoding"
        };
        return Err(IngestError(format!("no extractable text found; {hint}")));
    }
    Ok(pages)
}

/// Load a document from disk, returning `(doc_id, pages)`. Format is
/// chosen by content first, so a misnamed file still loads correctly.
pub fn load_document(path: &Path) -> Result<(String, Vec<Page>), IngestError> {
    let data = std::fs::read(path)
        .map_err(|err| IngestError(format!("cannot read {}: {err}", path.display())))?;
    let doc_id = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_string());
    let source = path.display().to_string();
    if data.starts_with(b"%PDF") {
        Ok((doc_id, extract_pdf_pages(&data, &source)?))
    } else {
        let text = match String::from_utf8(data.clone()) {
            Ok(text) => text,
            Err(_) => data.iter().map(|&byte| byte as char).collect(),
        };
        Ok((doc_id, parse_paged_text(&text, &source)?))
    }
}
