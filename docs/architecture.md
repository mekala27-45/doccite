# doccite architecture

## The span invariant

Everything in doccite serves one invariant: for every citation, the
page text at the cited character span equals the quoted text, exactly.
Character offsets are used rather than byte offsets so a span means the
same thing to a human counting characters and to the audit code, and so
non-ASCII text does not shift spans.

Consequences that follow from the invariant:

- Chunking slices page text; it never reconstructs text by joining
  pieces with normalised whitespace.
- Sentence spans, table row spans, and claim spans are all computed in
  page coordinates from the start, never re-derived later by searching
  for the quoted string (search would find the wrong occurrence when a
  sentence repeats).
- The audit is an exact string comparison. A fuzzy match would hide
  precisely the bugs the audit exists to catch.

## Pipeline stages

### Ingest (`src/ingest.rs`, `src/inflate.rs`)

Two input shapes produce `Vec<Page>`:

1. Page-marker text: `--- PAGE n ---` lines or form feeds split pages.
2. Portable document format: content streams are located by scanning
   for stream/endstream pairs, FlateDecode streams are inflated by the
   DEFLATE implementation in `inflate.rs` (stored, fixed-Huffman, and
   dynamic-Huffman blocks; zlib wrapper), and text is pulled from Tj,
   TJ, and quote operators by a small tokenizer. Literal string escapes
   (including octal and line continuations) and UTF-16BE byte order
   marks are handled.

Failure is explicit: encrypted files, files with no extractable text,
and corrupt compressed streams return errors with reasons. There is no
path where extraction quietly returns garbage that later stages treat
as evidence; garbage that does slip through a custom font encoding
still has to survive retrieval, coverage gates, and span verification
before it can appear in an answer, and it appears verbatim so a
reviewer sees it for what it is.

Pagination note: one text-bearing content stream becomes one page. That
matches the common producer layout. Files that split or merge page
content across streams paginate approximately; this is a documented
limit, and the page-marker format is the escape hatch for documents
processed by a fuller extractor.

### Chunking (`src/chunking.rs`)

Pages split into blank-line-separated blocks. A block is a table when
at least two rows carry at least two pipe separators, or at least three
rows show aligned columns (runs of two or more spaces between fields).
Table blocks become single chunks regardless of size: a headerless row
fragment is worse than an oversized chunk.

Prose blocks split into sentences (terminal punctuation, optional
closing quote or bracket, whitespace, likely sentence start). Sentences
pack into chunks up to a character budget (700 by default) with a
configurable sentence overlap (1 by default) so boundary facts are
retrievable from both sides. A single sentence longer than the budget
is hard-split on word boundaries with character overlap.

### Index and retrieve (`src/index.rs`, `src/retrieve.rs`)

Tokenization lowercases, keeps decimal numbers whole (0.3, 7.2), drops
stopwords, and applies light suffix stemming so inflections align
between questions and documents. The BM25 index (k1 = 1.5, b = 0.75)
stores term frequencies, document lengths, postings, and Robertson idf
with a guard against negative values. Search touches only chunks in the
postings of query terms and breaks score ties by chunk id, so results
are deterministic.

The retriever adds two signals on top of raw scores: normalised score
(within-query ranking) and coverage, the share of distinct question
content terms present in the retrieved set. Coverage is the primary
refusal signal because it separates "document does not cover this"
from "document covers this but phrased it differently" better than raw
BM25 magnitude, which is not comparable across queries.

### Answer (`src/answer.rs`)

`AnswerEngine::ask` runs three refusal gates before composing anything:
coverage at least 0.65, top BM25 score at least 1.0, and after
composition, best-claim support at least 0.30 of question terms. The
coverage default comes from the evaluation sweep (best band 0.65 to
0.70; lower edge chosen). Each refusal names the failing gate, the
observed value, and the threshold.

Composition goes through the `ModelAdapter` trait. The default
`ExtractiveAdapter` scores candidate sentences (and table rows) by
idf-weighted question-term overlap, deduplicates by span, caps claims
at three, and presents them in document order. Any adapter, including a
hosted language model adapter, must return claims with citation spans;
the engine verifies each span against the page text and drops failures.
An adapter that returns nothing, or only unverifiable claims, produces
a refusal. This is the seam where generated prose can be added without
weakening the provenance guarantee.

### Audit (`src/audit.rs`)

`audit_answer` re-derives the found text for every citation from the
page texts and labels it verified, mismatch, or missing_page. Export
is JSON (with answer context and a summary including citation
precision) or CSV for spreadsheet review. The audit needs only the
answer and the pages, so a third party can re-run verification
independently of the answering path.

### Evaluate (`src/evaluate.rs`)

Three synthetic documents, 30 labeled questions (21 answerable with
known evidence pages, 9 unanswerable including vocabulary-borrowing
near misses). Metrics: recall@3, citation precision over all emitted
citations, refusal accuracy, and a coverage-threshold sweep from 0.00
to 0.90 in 0.05 steps. Quality gates (recall@3 >= 0.90, citation
precision >= 0.95, refusal accuracy >= 0.90) make `doccite eval` exit
nonzero on regression. The corpus is a mechanics regression harness,
not a benchmark claim; the README says so next to the numbers.

### CLI (`src/cli.rs`)

Hand-parsed flags, four commands (demo, ask, audit, eval), exit codes
0 for success, 1 for runtime or gate failure, 2 for usage errors. The
demo embeds the example document at compile time with `include_str!`
so it works from any working directory, while the same file ships in
`examples/` for use with ask and audit.

## Extension points

- A dense embedding retriever can replace `Bm25Index` behind
  `Retriever` if it returns scored chunks; coverage, refusal, and audit
  are retriever-agnostic.
- A hosted model adapter implements `ModelAdapter`; span verification
  in the engine is not optional and cannot be bypassed by an adapter.
- New ingest formats need only produce `Vec<Page>` with stable page
  numbers; everything downstream is format-blind.
