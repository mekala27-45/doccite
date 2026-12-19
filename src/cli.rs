//! Command line interface, parsed by hand so the crate needs no
//! dependencies. Commands: `demo`, `ask`, `audit`, `eval`.

use std::path::{Path, PathBuf};

use crate::answer::AnswerEngine;
use crate::audit::{audit_answer, audit_summary, write_audit};
use crate::chunking::chunk_document;
use crate::evaluate::run_evaluation;
use crate::index::Bm25Index;
use crate::ingest::{load_document, parse_paged_text};
use crate::models::{Answer, Page};
use crate::retrieve::Retriever;

const SAMPLE_DOCUMENT: &str = include_str!("../examples/sample_document.txt");

const USAGE: &str = "\
doccite - chat with long documents, every claim cited to a page and span

USAGE:
    doccite demo
    doccite ask --doc PATH --question TEXT
    doccite audit --doc PATH --question TEXT --out PATH
    doccite eval

COMMANDS:
    demo    Run end to end on the bundled example document: one answered
            question with citations, one refused question.
    ask     Answer a question from a document, or refuse with a reason.
            PATH may be a page-marker text file or a portable document
            format file with extractable text.
    audit   Answer, then write a citation audit file (JSON, or CSV when
            the output path ends in .csv) verifying every cited span.
    eval    Run the labeled evaluation suite, print metrics and the
            refusal threshold sweep, exit nonzero if a quality gate
            fails.
";

struct Flags {
    doc: Option<PathBuf>,
    question: Option<String>,
    out: Option<PathBuf>,
}

fn parse_flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags {
        doc: None,
        question: None,
        out: None,
    };
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let value = args
            .get(i + 1)
            .ok_or_else(|| format!("flag {flag} needs a value"))?;
        match flag {
            "--doc" => flags.doc = Some(PathBuf::from(value)),
            "--question" => flags.question = Some(value.clone()),
            "--out" => flags.out = Some(PathBuf::from(value)),
            other => return Err(format!("unknown flag: {other}")),
        }
        i += 2;
    }
    Ok(flags)
}

fn build_engine(doc_id: &str, pages: Vec<Page>) -> Result<AnswerEngine, String> {
    let chunks = chunk_document(&pages, doc_id, 700, 1);
    if chunks.is_empty() {
        return Err("document produced no chunks; it may be empty".to_string());
    }
    let index = Bm25Index::new(chunks)?;
    Ok(AnswerEngine::new(Retriever::new(index), pages))
}

fn load_engine(path: &Path) -> Result<(AnswerEngine, Vec<Page>), String> {
    let (doc_id, pages) = load_document(path).map_err(|err| err.to_string())?;
    let engine = build_engine(&doc_id, pages.clone())?;
    Ok((engine, pages))
}

fn print_answer(answer: &Answer) {
    println!("Question: {}", answer.question);
    if answer.refused {
        println!("Refused: {}", answer.refusal_reason);
        println!(
            "Evidence: top score {:.2}, term coverage {:.0}%",
            answer.top_score,
            answer.coverage * 100.0
        );
    } else {
        println!("Answer: {}", answer.text);
        println!(
            "Confidence: {:.2} (top score {:.2}, term coverage {:.0}%)",
            answer.confidence,
            answer.top_score,
            answer.coverage * 100.0
        );
        for claim in &answer.claims {
            println!(
                "  cite {} \"{}\"",
                claim.citation.label(),
                claim.citation.quoted_text
            );
        }
    }
}

fn cmd_demo() -> i32 {
    let pages = match parse_paged_text(SAMPLE_DOCUMENT, "examples/sample_document.txt") {
        Ok(pages) => pages,
        Err(err) => {
            eprintln!("error: {err}");
            return 1;
        }
    };
    let page_count = pages.len();
    let engine = match build_engine("sample_document", pages) {
        Ok(engine) => engine,
        Err(err) => {
            eprintln!("error: {err}");
            return 1;
        }
    };
    println!("doccite demo: examples/sample_document.txt ({page_count} pages)");
    println!();
    let answered = engine.ask(
        "What chilled water supply temperature is maintained for the cooling coils?",
    );
    print_answer(&answered);
    println!();
    let refused = engine.ask("What is the cafeteria menu for Fridays in the office building?");
    print_answer(&refused);
    if answered.refused || !refused.refused {
        eprintln!("error: demo expectations not met");
        return 1;
    }
    0
}

fn cmd_ask(flags: Flags) -> i32 {
    let (Some(doc), Some(question)) = (flags.doc, flags.question) else {
        eprintln!("error: ask needs --doc PATH and --question TEXT\n\n{USAGE}");
        return 2;
    };
    match load_engine(&doc) {
        Ok((engine, _pages)) => {
            print_answer(&engine.ask(&question));
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn cmd_audit(flags: Flags) -> i32 {
    let (Some(doc), Some(question), Some(out)) = (flags.doc, flags.question, flags.out) else {
        eprintln!(
            "error: audit needs --doc PATH, --question TEXT, and --out PATH\n\n{USAGE}"
        );
        return 2;
    };
    match load_engine(&doc) {
        Ok((engine, pages)) => {
            let answer = engine.ask(&question);
            print_answer(&answer);
            let records = audit_answer(&answer, &pages);
            match write_audit(&records, &out, Some(&answer)) {
                Ok(path) => {
                    let summary = audit_summary(&records);
                    println!(
                        "Audit written to {}: {}/{} citations verified (precision {:.2})",
                        path.display(),
                        summary.verified,
                        summary.total_citations,
                        summary.citation_precision
                    );
                    0
                }
                Err(err) => {
                    eprintln!("error: cannot write audit file: {err}");
                    1
                }
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn cmd_eval() -> i32 {
    let report = run_evaluation();
    println!("doccite evaluation");
    println!(
        "Corpus: {} documents, {} labeled questions ({} answerable, {} unanswerable)",
        report.documents, report.total_questions, report.answerable, report.unanswerable
    );
    println!();
    println!("metric                 value");
    println!("---------------------  -----");
    println!("recall@{}               {:.3}", report.k, report.recall_at_k);
    println!(
        "citation precision     {:.3}  ({} citations checked)",
        report.citation_precision, report.citations_checked
    );
    println!("refusal accuracy       {:.3}", report.refusal_accuracy);
    println!(
        "answered / refused     {} / {}",
        report.answered, report.refused
    );
    println!();
    println!("refusal calibration sweep (coverage threshold -> refusal accuracy):");
    for (threshold, accuracy) in &report.sweep {
        println!("  {threshold:.2}  {accuracy:.3}");
    }
    println!("best threshold in sweep: {:.2}", report.best_threshold);
    println!();
    let mut all_passed = true;
    for gate in &report.gates {
        let status = if gate.passed { "PASS" } else { "FAIL" };
        if !gate.passed {
            all_passed = false;
        }
        println!(
            "gate {:<20} {:.3} >= {:.2}  {status}",
            gate.name, gate.value, gate.threshold
        );
    }
    if all_passed {
        0
    } else {
        eprintln!("error: evaluation quality gate failed");
        1
    }
}

/// Entry point shared by the binary and integration tests. Returns a
/// process exit code.
pub fn run(args: Vec<String>) -> i32 {
    let Some(command) = args.first() else {
        println!("{USAGE}");
        return 2;
    };
    match command.as_str() {
        "demo" => cmd_demo(),
        "eval" => cmd_eval(),
        "ask" | "audit" => match parse_flags(&args[1..]) {
            Ok(flags) => {
                if command == "ask" {
                    cmd_ask(flags)
                } else {
                    cmd_audit(flags)
                }
            }
            Err(err) => {
                eprintln!("error: {err}\n\n{USAGE}");
                2
            }
        },
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            0
        }
        other => {
            eprintln!("error: unknown command: {other}\n\n{USAGE}");
            2
        }
    }
}
