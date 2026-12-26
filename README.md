# doccite

Chat with long documents where every claim traces to a page and a
character span, and the system refuses when the evidence is weak instead
of guessing.

Live demo: https://mekala27-45.github.io/doccite/

## Follow a search term

In the browser reader, select a term with a page number to open its verified passage. A term can match a retrieved passage without appearing in a cited sentence. An unmatched term refers to the top retrieved passages, not necessarily the entire document. A matching word does not establish that a claim answers the question.

The browser can export a JSON audit for refused questions, including the typed question, refusal reason and term status. CSV remains limited to returned citations. These controls do not change the Rust CLI. Run `node --test web-tests/evidence.test.mjs` to check the browser logic.

## Problem

Analysts and engineers ask questions of long documents: operations
handbooks, specifications, protocols, contracts. A fluent answer with no
provenance is not usable when a number has to be defended in review.
Worse, a system that always answers will eventually state a figure the
document never contained, with the same confident tone as a correct
answer.

doccite takes the opposite trade. Every claim in an answer is a sentence
copied verbatim from the document, cited to an exact page and character
span. When the retrieved evidence does not cover the question well
enough, doccite refuses and says why, with the numbers behind the
decision. A reviewer can export a citation audit file and verify every
span against the source text without trusting the answering code.

## Who it is for

An analyst or engineer who needs answers from long documents where every
claim must trace back to a page and span, and who would rather get a
clear refusal than a plausible guess.

## Quickstart

Requires a stable Rust toolchain. There are no external crates, so the
build works offline once the toolchain is installed.

```sh
cargo run -- demo
```

The demo runs end to end on the bundled example
(`examples/sample_document.txt`, a four page facility operations
handbook with a thresholds table). It answers one question with
citations and refuses one off-topic question:

```text
doccite demo: examples/sample_document.txt (4 pages)

Question: What chilled water supply temperature is maintained for the cooling coils?
Answer: The chilled water supply temperature for the cooling coils is maintained at 7 degrees Celsius. [p. 1, chars 193-287] Variable speed pumps circulate chilled water through the primary loop. [p. 1, chars 288-358] Chilled water supply | 9 C | 11 C [p. 4, chars 179-212]
Confidence: 1.00 (top score 7.97, term coverage 100%)

Question: What is the cafeteria menu for Fridays in the office building?
Refused: only 20% of the question terms appear in the retrieved evidence, below the 65% coverage threshold; the document likely does not cover this topic
```

Other commands:

```sh
# Ask a question of your own document. PATH may be a page-marker text
# file or a portable document format file with extractable text.
cargo run -- ask --doc examples/sample_document.txt \
  --question "How many minutes of runtime do the batteries provide at full load?"

# Answer, then write a citation audit (JSON, or CSV for a .csv path)
# verifying every cited span against the page text.
cargo run -- audit --doc examples/sample_document.txt \
  --question "What is the critical threshold for supply air temperature in the table?" \
  --out audit.json

# Run the labeled evaluation suite. Exits nonzero if a quality gate
# fails.
cargo run -- eval

cargo test
```

Input formats:

- Page-marker text: pages separated by lines such as `--- PAGE 3 ---`
  (form feed characters also split pages). This is the format of the
  bundled example, and a handy interchange format when an upstream
  extractor already produced per-page text.
- Portable document format files with embedded, extractable text. The
  extractor reads content streams, inflates FlateDecode streams with a
  small DEFLATE inflater written for this project (the Rust standard
  library has no zlib), and pulls text from the Tj, TJ, and quote
  text-showing operators. Encrypted files, scanned images, and custom
  font encodings without a ToUnicode map fail with a clear error rather
  than producing silently wrong citations.

## Architecture

```text
 document file
      |
      v
  ingest -------- per-page text (page-marker text, or portable
      |           document format streams + inflate)
      v
  chunking ------ offset-exact chunks; tables kept whole, prose split
      |           on sentence boundaries with overlap
      v
  index --------- BM25 inverted index, built from scratch
      |
      v
  retrieve ------ ranked chunks + coverage and score signals
      |
      v
  answer -------- refusal policy gates, then claim composition through
      |           the ModelAdapter trait (extractive by default);
      |           every claim span verified before it is published
      v
  audit --------- per-citation span verification, JSON/CSV export

  evaluate ------ labeled corpus, metrics, refusal threshold sweep
```

Module map: `models` (data types and the span invariant), `ingest`,
`inflate`, `chunking`, `index`, `retrieve`, `answer`, `audit`,
`evaluate`, `cli`. See `docs/architecture.md` for the longer version.

## Design decisions and tradeoffs

- **Citations are spans, not pages.** A citation carries page number
  plus start and end character offsets, and the quoted text must match
  the page text at that span exactly. Chunking therefore never re-joins
  text with normalised spacing; every chunk is a literal slice of its
  page. This constraint shapes the whole pipeline and is what makes the
  audit a simple exact comparison.
- **Extractive by default.** The default `ModelAdapter` implementation
  composes answers from verbatim sentences ranked by idf-weighted term
  overlap. Extractive answers read less fluently than generated prose,
  but they cannot invent a figure. A hosted language model can plug in
  through the same trait; the engine verifies every returned span and
  drops claims whose citations do not check out, so a model that
  fabricates a citation loses that claim instead of publishing it.
- **Lexical retrieval for the offline core.** BM25 is deterministic,
  needs no downloaded weights, and its scores are easy to reason about
  when calibrating refusal. The cost is real: a paraphrase sharing no
  vocabulary with the source will not match. Light suffix stemming
  (maintained/maintain, receiving/receive) closes the most common gap.
  The retriever interface is narrow so a dense embedding index can
  replace BM25 later without touching answering or audit code.
- **Tables stay whole.** A table block (pipe-delimited rows, or columns
  aligned with runs of spaces) becomes one chunk even when it exceeds
  the prose size budget. Splitting between rows strips the header from
  the data and makes fragments meaningless. At answer time, individual
  table rows are offered as claim candidates, so a figure inside a
  table is cited by its exact row span.
- **Refusal is a calibrated decision, not a vibe.** Three gates: term
  coverage of the question in the retrieved evidence, the top BM25
  score, and the support of the best single sentence. The coverage
  threshold (0.65) comes from the sweep in the evaluation suite, printed
  by `doccite eval` so the calibration stays auditable. Refusals state
  the failing number and the threshold.
- **No dependencies.** Argument parsing, JSON and CSV writing, BM25,
  and DEFLATE inflation are all implemented on the standard library.
  Builds are reproducible offline and there is no supply chain surface.
  The cost is a smaller feature set than a crate-based build, accepted
  deliberately for a tool whose job is trust.

## Evaluation

`cargo run -- eval` runs a labeled synthetic corpus: 3 documents from
unrelated domains (data centre cooling, water treatment, software
release operations), 30 questions, 21 answerable with a known evidence
page and 9 unanswerable, including near-miss questions that borrow
document vocabulary to ask about things the document never states.

Results from the current build:

| Metric | Value | Gate |
| --- | --- | --- |
| recall@3 | 1.000 | >= 0.90 |
| citation precision | 1.000 (43 citations checked) | >= 0.95 |
| refusal accuracy | 1.000 | >= 0.90 |

Refusal calibration sweep (coverage threshold to refusal accuracy):
accuracy rises from 0.900 at thresholds 0.00 to 0.50, through 0.933 at
0.55 and 0.967 at 0.60, reaches 1.000 in the 0.65 to 0.70 band, then
falls as answerable questions start being refused (0.933 at 0.75, 0.633
at 0.90). The shipped default, 0.65, is the lower edge of the best band:
when thresholds tie, favour answering, since the citations let a user
judge the evidence either way.

Honest framing: the corpus is synthetic and small. It is a regression
harness for pipeline mechanics (span integrity, table handling, refusal
behaviour), not evidence of performance on arbitrary real documents.
Perfect scores here mean the mechanics hold on known ground truth, not
that the problem is solved. Gates sit below the achieved values so a
real regression fails the build while harmless jitter does not.

The test suite has 54 tests: unit tests for the inflater plus
integration tests per module covering ingestion (including compressed
and uncompressed portable document format streams), chunking offsets,
table detection, retrieval, answering, refusal, audit tamper detection,
fabricated-citation dropping, evaluation gates, and CLI exit codes.

## Security and observability

- No network access, no credentials, no telemetry. Documents never leave
  the machine; the binary reads files named on the command line and
  writes only the audit file path the user passes.
- No external crates, so there is no dependency supply chain to audit.
- Untrusted input handling: the portable document format parser is a
  bounded scanner, not a full interpreter. It does not execute embedded
  content, follow references, or decompress without limit checks in the
  inflater (invalid distances, over-subscribed Huffman codes, and
  truncated streams are errors). Encrypted documents are refused.
- Every answer prints its evidence signals (top score, term coverage,
  confidence) and every refusal prints the failing gate with numbers,
  so behaviour is explainable from the terminal output alone. The audit
  export gives a machine-readable record: question, claim, chunk id,
  page, span, quoted text, found text, verification status, score.

## Known limits

- Portable document format extraction is minimal by design: one content
  stream is treated as one page, reading order follows stream order
  (multi-column layouts can interleave), and fonts with custom encodings
  and no ToUnicode map will extract as garbage or fail. Scanned
  documents need OCR upstream; the page-marker text format is the
  supported path for text produced by a fuller extractor.
- Lexical retrieval misses paraphrases with no shared vocabulary, and
  near-miss questions that reuse document terms for an unstated fact are
  the hardest refusal case; the coverage gate is calibrated against
  them but cannot catch all of them.
- Extractive answers can include a relevant but secondary sentence
  alongside the main claim (the demo shows a table row cited next to
  the primary sentence). Claims are capped at three and ranked, but
  fluency and tightness are traded for verifiability.
- Sentence splitting is a conservative heuristic; abbreviations can
  split early. This costs a little retrieval quality and never breaks
  span integrity.
- One document per invocation; there is no persistent index or
  cross-document search yet.

## Roadmap

- Persistent index format so large documents are indexed once.
- Optional dense embedding retriever behind the existing retriever
  interface, with the same refusal and audit layers on top.
- A hosted model adapter example showing claim composition with span
  verification enforced by the engine.
- Multi-document collections with per-document citation provenance.
- Better portable document format support: ToUnicode maps and layout
  aware reading order, measured against the same evaluation harness.

## License

MIT. See `LICENSE`.
