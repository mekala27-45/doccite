use doccite::inflate::inflate_zlib;
use doccite::ingest::{extract_pdf_pages, parse_paged_text};

#[test]
fn parses_page_markers() {
    let pages = parse_paged_text(
        "--- PAGE 1 ---\nFirst page text.\n\n--- PAGE 2 ---\nSecond page text.",
        "test",
    )
    .unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].number, 1);
    assert_eq!(pages[0].text, "First page text.");
    assert_eq!(pages[1].number, 2);
    assert_eq!(pages[1].text, "Second page text.");
}

#[test]
fn text_without_markers_is_one_page() {
    let pages = parse_paged_text("Just one page of text.", "test").unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].number, 1);
}

#[test]
fn form_feed_splits_pages() {
    let pages = parse_paged_text("Page one.\u{000C}Page two.", "test").unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[1].text, "Page two.");
}

#[test]
fn empty_document_is_an_error() {
    assert!(parse_paged_text("   \n\n  ", "test").is_err());
}

#[test]
fn preamble_before_first_marker_becomes_page_one() {
    let pages = parse_paged_text("Title page.\n--- PAGE 2 ---\nBody.", "test").unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].text, "Title page.");
    assert_eq!(pages[1].number, 2);
}

fn pdf_with_stream(stream: &[u8], filter: bool) -> Vec<u8> {
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Length ");
    pdf.extend_from_slice(stream.len().to_string().as_bytes());
    if filter {
        pdf.extend_from_slice(b" /Filter /FlateDecode");
    }
    pdf.extend_from_slice(b" >>\nstream\n");
    pdf.extend_from_slice(stream);
    pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    pdf
}

/// Wrap bytes in a zlib stream using a stored (uncompressed) DEFLATE
/// block. The inflater ignores the Adler-32 trailer value.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01, 0x01];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(&[0, 0, 0, 1]);
    out
}

#[test]
fn extracts_text_from_uncompressed_stream() {
    let pdf = pdf_with_stream(b"BT (Hello cited world) Tj ET", false);
    let pages = extract_pdf_pages(&pdf, "test").unwrap();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].text.contains("Hello cited world"));
}

#[test]
fn extracts_text_from_flate_decode_stream() {
    let content = b"BT (Compressed evidence lives here) Tj ET";
    let pdf = pdf_with_stream(&zlib_stored(content), true);
    let pages = extract_pdf_pages(&pdf, "test").unwrap();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].text.contains("Compressed evidence lives here"));
}

#[test]
fn extracts_tj_array_text() {
    let pdf = pdf_with_stream(b"BT [(Chilled) 120 ( water) -80 ( supply)] TJ ET", false);
    let pages = extract_pdf_pages(&pdf, "test").unwrap();
    assert!(pages[0].text.contains("Chilled water supply"));
}

#[test]
fn literal_string_escapes_are_decoded() {
    let pdf = pdf_with_stream(br"BT (Cost \(total\) is 5) Tj ET", false);
    let pages = extract_pdf_pages(&pdf, "test").unwrap();
    assert!(pages[0].text.contains("Cost (total) is 5"));
}

#[test]
fn rejects_non_pdf_bytes() {
    assert!(extract_pdf_pages(b"not a document", "test").is_err());
}

#[test]
fn rejects_encrypted_documents() {
    let mut pdf = pdf_with_stream(b"BT (Secret) Tj ET", false);
    pdf.extend_from_slice(b"trailer << /Encrypt 2 0 R >>");
    let err = extract_pdf_pages(&pdf, "test").unwrap_err();
    assert!(err.to_string().contains("encrypted"));
}

#[test]
fn pdf_without_text_is_a_clear_error() {
    let pdf = pdf_with_stream(b"0 0 m 100 100 l S", false);
    let err = extract_pdf_pages(&pdf, "test").unwrap_err();
    assert!(err.to_string().contains("no extractable text"));
}

#[test]
fn inflate_zlib_round_trip_stored() {
    let data = b"span level citations need exact offsets";
    assert_eq!(inflate_zlib(&zlib_stored(data)).unwrap(), data);
}
