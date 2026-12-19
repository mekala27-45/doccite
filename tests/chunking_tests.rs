use doccite::chunking::{chunk_document, chunk_page, is_table_block, sentence_spans};
use doccite::models::{char_slice, ChunkKind, Page};

fn page(text: &str) -> Page {
    Page::new(1, text)
}

#[test]
fn chunk_text_always_matches_page_span() {
    let text = "First sentence here. Second sentence follows it. Third one ends the page.";
    let pages = vec![page(text)];
    let chunks = chunk_document(&pages, "doc", 700, 1);
    assert!(!chunks.is_empty());
    for chunk in &chunks {
        assert_eq!(char_slice(text, chunk.start_char, chunk.end_char), chunk.text);
    }
}

#[test]
fn pipe_table_is_one_table_chunk() {
    let text = "Thresholds follow.\n\nMetric | Warning | Critical\nSupply air | 24 C | 27 C\nHumidity | 60 percent | 70 percent\n\nClosing note here.";
    let chunks = chunk_page(&page(text), "doc", 700, 1, 0);
    let tables: Vec<_> = chunks.iter().filter(|c| c.kind == ChunkKind::Table).collect();
    assert_eq!(tables.len(), 1);
    assert!(tables[0].text.contains("Metric | Warning | Critical"));
    assert!(tables[0].text.contains("Humidity | 60 percent | 70 percent"));
}

#[test]
fn aligned_columns_count_as_table() {
    let block = "Name    Value   Unit\nAlpha   10      metres\nBeta    20      metres\nGamma   30      metres";
    assert!(is_table_block(block));
}

#[test]
fn ordinary_prose_is_not_a_table() {
    assert!(!is_table_block("One sentence only."));
    assert!(!is_table_block("First line of prose.\nSecond line of prose."));
}

#[test]
fn table_stays_whole_even_when_oversized() {
    let mut rows = String::from("Metric | Warning | Critical\n");
    for i in 0..40 {
        rows.push_str(&format!("Sensor number {i} | {i} units | {} units\n", i + 10));
    }
    let chunks = chunk_page(&page(rows.trim_end()), "doc", 200, 1, 0);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].kind, ChunkKind::Table);
}

#[test]
fn prose_packs_sentences_up_to_budget() {
    let sentence = "The pump circulates chilled water through the primary loop. ";
    let text = sentence.repeat(10);
    let chunks = chunk_page(&page(text.trim_end()), "doc", 200, 0, 0);
    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.end_char - chunk.start_char <= 200);
    }
}

#[test]
fn overlap_repeats_boundary_sentence() {
    let text = "Alpha fact one is stated here. Bravo fact two is stated here. Charlie fact three is stated here. Delta fact four is stated here.";
    let chunks = chunk_page(&page(text), "doc", 90, 1, 0);
    assert!(chunks.len() >= 2);
    // With one sentence of overlap, the last sentence of chunk one is
    // the first sentence of chunk two.
    let first = &chunks[0].text;
    let second = &chunks[1].text;
    let boundary = first.rsplit(". ").next().unwrap_or(first);
    assert!(second.starts_with(boundary.trim_end_matches('.')));
}

#[test]
fn sentence_spans_have_exact_offsets() {
    let text = "First sentence. Second sentence! Third?";
    let spans = sentence_spans(text, 0);
    assert_eq!(spans.len(), 3);
    assert_eq!(char_slice(text, spans[0].0, spans[0].1), "First sentence.");
    assert_eq!(char_slice(text, spans[1].0, spans[1].1), "Second sentence!");
    assert_eq!(char_slice(text, spans[2].0, spans[2].1), "Third?");
}

#[test]
fn sentence_spans_respect_base_offset() {
    let spans = sentence_spans("Hello world.", 100);
    assert_eq!(spans, vec![(100, 112)]);
}

#[test]
fn long_sentence_is_hard_split_within_budget() {
    let text = format!("{} end.", "word ".repeat(120));
    let chunks = chunk_page(&page(text.trim_end()), "doc", 200, 1, 0);
    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.end_char - chunk.start_char <= 200);
        assert_eq!(
            char_slice(text.trim_end(), chunk.start_char, chunk.end_char),
            chunk.text
        );
    }
}

#[test]
fn chunk_ids_are_unique_across_pages() {
    let pages = vec![
        Page::new(1, "Page one has a sentence."),
        Page::new(2, "Page two has a sentence."),
    ];
    let chunks = chunk_document(&pages, "doc", 700, 1);
    let mut ids: Vec<&str> = chunks.iter().map(|c| c.id.as_str()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), chunks.len());
    assert_eq!(chunks[1].page_number, 2);
}

#[test]
fn unicode_offsets_are_character_based() {
    let text = "Température du hall. Le seuil critique est 27 degrés.";
    let chunks = chunk_page(&page(text), "doc", 700, 1, 0);
    for chunk in &chunks {
        assert_eq!(char_slice(text, chunk.start_char, chunk.end_char), chunk.text);
    }
    let spans = sentence_spans(text, 0);
    assert_eq!(
        char_slice(text, spans[1].0, spans[1].1),
        "Le seuil critique est 27 degrés."
    );
}
