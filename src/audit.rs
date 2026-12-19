//! Citation audit: verify every citation span against the source text.
//!
//! The audit is the trust surface of the system. Anyone reviewing an
//! answer can export the audit file and check, without trusting the
//! answering code, that each quoted span really sits at the cited page
//! and character offsets. Verification is an exact string comparison,
//! not a fuzzy match, because the pipeline is built so exactness always
//! holds; a mismatch means a bug or tampering, and either way it should
//! be loud.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::models::{char_slice, Answer, AuditRecord, Page};

/// Verify each citation in an answer against the page texts.
pub fn audit_answer(answer: &Answer, pages: &[Page]) -> Vec<AuditRecord> {
    let by_number: HashMap<usize, &Page> =
        pages.iter().map(|page| (page.number, page)).collect();
    answer
        .claims
        .iter()
        .map(|claim| {
            let citation = &claim.citation;
            let (found_text, status) = match by_number.get(&citation.page_number) {
                None => (String::new(), "missing_page"),
                Some(page) => {
                    let found = char_slice(&page.text, citation.start_char, citation.end_char);
                    let status = if found == citation.quoted_text {
                        "verified"
                    } else {
                        "mismatch"
                    };
                    (found, status)
                }
            };
            AuditRecord {
                question: answer.question.clone(),
                claim_text: claim.text.clone(),
                chunk_id: citation.chunk_id.clone(),
                page_number: citation.page_number,
                start_char: citation.start_char,
                end_char: citation.end_char,
                quoted_text: citation.quoted_text.clone(),
                found_text,
                status: status.to_string(),
                score: citation.score,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditSummary {
    pub total_citations: usize,
    pub verified: usize,
    pub mismatched: usize,
    pub missing_page: usize,
    pub citation_precision: f64,
}

pub fn audit_summary(records: &[AuditRecord]) -> AuditSummary {
    let total = records.len();
    let verified = records.iter().filter(|r| r.verified()).count();
    AuditSummary {
        total_citations: total,
        verified,
        mismatched: records.iter().filter(|r| r.status == "mismatch").count(),
        missing_page: records
            .iter()
            .filter(|r| r.status == "missing_page")
            .count(),
        citation_precision: if total == 0 {
            1.0
        } else {
            verified as f64 / total as f64
        },
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn record_json(record: &AuditRecord, indent: &str) -> String {
    format!(
        "{{\n\
         {i}  \"question\": \"{q}\",\n\
         {i}  \"claim_text\": \"{claim}\",\n\
         {i}  \"chunk_id\": \"{chunk}\",\n\
         {i}  \"page_number\": {page},\n\
         {i}  \"start_char\": {start},\n\
         {i}  \"end_char\": {end},\n\
         {i}  \"quoted_text\": \"{quoted}\",\n\
         {i}  \"found_text\": \"{found}\",\n\
         {i}  \"status\": \"{status}\",\n\
         {i}  \"score\": {score:.4}\n\
         {i}}}",
        i = indent,
        q = json_escape(&record.question),
        claim = json_escape(&record.claim_text),
        chunk = json_escape(&record.chunk_id),
        page = record.page_number,
        start = record.start_char,
        end = record.end_char,
        quoted = json_escape(&record.quoted_text),
        found = json_escape(&record.found_text),
        status = record.status,
        score = record.score,
    )
}

pub fn audit_json(records: &[AuditRecord], answer: Option<&Answer>) -> String {
    let summary = audit_summary(records);
    let question = answer
        .map(|a| a.question.as_str())
        .unwrap_or_else(|| records.first().map(|r| r.question.as_str()).unwrap_or(""));
    let citations = records
        .iter()
        .map(|record| format!("    {}", record_json(record, "    ")))
        .collect::<Vec<_>>()
        .join(",\n");
    format!(
        "{{\n\
         \x20 \"question\": \"{question}\",\n\
         \x20 \"refused\": {refused},\n\
         \x20 \"refusal_reason\": \"{reason}\",\n\
         \x20 \"answer_text\": \"{answer_text}\",\n\
         \x20 \"summary\": {{\n\
         \x20   \"total_citations\": {total},\n\
         \x20   \"verified\": {verified},\n\
         \x20   \"mismatched\": {mismatched},\n\
         \x20   \"missing_page\": {missing},\n\
         \x20   \"citation_precision\": {precision:.4}\n\
         \x20 }},\n\
         \x20 \"citations\": [\n{citations}\n  ]\n\
         }}\n",
        question = json_escape(question),
        refused = answer.map(|a| a.refused).unwrap_or(false),
        reason = json_escape(answer.map(|a| a.refusal_reason.as_str()).unwrap_or("")),
        answer_text = json_escape(answer.map(|a| a.text.as_str()).unwrap_or("")),
        total = summary.total_citations,
        verified = summary.verified,
        mismatched = summary.mismatched,
        missing = summary.missing_page,
        precision = summary.citation_precision,
        citations = citations,
    )
}

fn csv_field(text: &str) -> String {
    if text.contains(',') || text.contains('"') || text.contains('\n') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

pub fn audit_csv(records: &[AuditRecord]) -> String {
    let mut out = String::from(
        "question,claim_text,chunk_id,page_number,start_char,end_char,\
         quoted_text,found_text,status,score\n",
    );
    for record in records {
        let fields = [
            csv_field(&record.question),
            csv_field(&record.claim_text),
            csv_field(&record.chunk_id),
            record.page_number.to_string(),
            record.start_char.to_string(),
            record.end_char.to_string(),
            csv_field(&record.quoted_text),
            csv_field(&record.found_text),
            record.status.clone(),
            format!("{:.4}", record.score),
        ];
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

/// Write the audit as JSON, or as CSV when the path ends in `.csv`.
pub fn write_audit(
    records: &[AuditRecord],
    out_path: &Path,
    answer: Option<&Answer>,
) -> std::io::Result<PathBuf> {
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let is_csv = out_path
        .extension()
        .map(|ext| ext.eq_ignore_ascii_case("csv"))
        .unwrap_or(false);
    let body = if is_csv {
        audit_csv(records)
    } else {
        audit_json(records, answer)
    };
    std::fs::write(out_path, body)?;
    Ok(out_path.to_path_buf())
}
