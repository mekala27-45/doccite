//! doccite: chat with long documents where every claim traces to a
//! page and character span, and the system refuses when evidence is
//! weak instead of guessing.
//!
//! Pipeline: `ingest` extracts per-page text, `chunking` splits pages
//! into offset-exact chunks (tables kept whole), `index` and `retrieve`
//! rank chunks with BM25, `answer` composes cited claims or refuses,
//! `audit` verifies citation spans for export, and `evaluate` runs the
//! labeled regression corpus with refusal calibration.

pub mod answer;
pub mod audit;
pub mod chunking;
pub mod cli;
pub mod evaluate;
pub mod index;
pub mod inflate;
pub mod ingest;
pub mod models;
pub mod retrieve;
