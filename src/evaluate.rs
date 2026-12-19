//! Evaluation on a labeled synthetic corpus.
//!
//! Three documents from unrelated domains (data centre cooling, water
//! treatment, software release operations), each with answerable
//! questions whose evidence page is known, and unanswerable questions
//! about topics the document never mentions. Metrics:
//!
//! - recall at k: share of answerable questions whose expected page
//!   appears in the top k retrieved chunks.
//! - citation precision: share of emitted citations whose span verifies
//!   exactly against the page text.
//! - refusal accuracy: share of all questions where the answer/refuse
//!   decision matches the label.
//! - threshold sweep: refusal accuracy as the coverage threshold varies,
//!   which is how the default threshold was calibrated. The sweep is
//!   printed by `doccite eval` so the calibration stays auditable.
//!
//! The corpus is synthetic and small by design: it is a regression
//! harness for the pipeline mechanics, not a claim about performance on
//! arbitrary real documents. The README states that limit plainly.

use std::collections::HashMap;

use crate::answer::{AnswerEngine, RefusalPolicy};
use crate::audit::audit_answer;
use crate::chunking::chunk_document;
use crate::index::Bm25Index;
use crate::ingest::parse_paged_text;
use crate::models::Page;
use crate::retrieve::Retriever;

pub struct LabeledQuestion {
    pub doc_id: &'static str,
    pub question: &'static str,
    pub answerable: bool,
    pub expected_page: Option<usize>,
}

const COOLING_DOC: &str = "\
--- PAGE 1 ---
The chilled water supply temperature for the cooling coils is maintained at 7 degrees Celsius. Return water temperature from the cooling coils is typically 13 degrees Celsius at full load. Variable speed pumps circulate chilled water through the primary loop. A differential pressure sensor across the primary loop controls pump speed.

--- PAGE 2 ---
Computer room air handler units supply air to the data halls at 18 degrees Celsius. Relative humidity in the data halls is maintained between 40 and 55 percent. Hot aisle containment panels separate exhaust air from supply air. Leak detection sensors under the raised floor trigger an alarm within 30 seconds of sensing water.

--- PAGE 3 ---
The uninterruptible power supply batteries provide 12 minutes of runtime at full load. Diesel generators start automatically and accept the building load within 45 seconds. Generator fuel tanks hold enough diesel for 72 hours of continuous operation. Battery strings are tested under load every quarter and weak cells are replaced.

--- PAGE 4 ---
The table lists warning and critical thresholds for hall conditions.

Metric | Warning | Critical
Supply air temperature | 24 C | 27 C
Relative humidity | 60 percent | 70 percent
Chilled water supply | 9 C | 11 C

Power usage effectiveness is measured monthly against a target of 1.35.
";

const WATER_DOC: &str = "\
--- PAGE 1 ---
Raw water enters the plant through intake screens that remove debris larger than 6 millimetres. Coagulation dosing adds alum at 28 milligrams per litre to bind fine particles. Flocculation basins mix the water slowly for 20 minutes so flocs can form and grow.

--- PAGE 2 ---
Rapid gravity filters remove suspended solids and reduce turbidity below 0.3 NTU. The filter backwash cycle runs every 48 hours or when head loss reaches 2 metres. Filtered water turbidity is monitored continuously and logged every minute.

--- PAGE 3 ---
Chlorine dosing maintains a free chlorine residual of 0.8 milligrams per litre in treated water. The contact tank provides 30 minutes of contact time before distribution. Lime dosing adjusts pH to keep treated water between 7.2 and 7.8.

--- PAGE 4 ---
Treated water is stored in a clear water reservoir holding 18 million litres. Distribution pumps maintain a pressure of 450 kilopascals at the plant outlet. Water quality samples are collected daily and tested for coliform bacteria.
";

const RELEASE_DOC: &str = "\
--- PAGE 1 ---
Every production release starts with a canary deployment receiving 5 percent of traffic for 30 minutes. Monitoring checks compare the canary error rate against the baseline error rate. The release proceeds to full rollout only when the canary error rate stays below 0.5 percent.

--- PAGE 2 ---
Feature flags allow risky changes to be disabled without a new deployment. Each feature flag has a named owner and an expiry date reviewed monthly. Stale feature flags older than 90 days are removed during the monthly cleanup.

--- PAGE 3 ---
The on call engineer acknowledges paging alerts within 15 minutes. The incident commander opens a bridge call for severity one incidents. A post incident review is published within five business days of the incident closing.

--- PAGE 4 ---
Rollback restores the previous release version within 10 minutes using stored artefacts. Database migrations must stay backward compatible for at least two release versions. A change freeze applies during the final week of each financial quarter.
";

pub fn corpus_documents() -> Vec<(&'static str, &'static str)> {
    vec![
        ("cooling-operations", COOLING_DOC),
        ("water-treatment", WATER_DOC),
        ("release-operations", RELEASE_DOC),
    ]
}

pub fn labeled_questions() -> Vec<LabeledQuestion> {
    use LabeledQuestion as Q;
    vec![
        // Cooling operations: answerable.
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(1),
            question: "What chilled water supply temperature is maintained for the cooling coils?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(2),
            question: "What relative humidity is maintained in the data halls?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(2),
            question: "How quickly do leak detection sensors under the raised floor trigger an alarm?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(3),
            question: "How many minutes of runtime do the uninterruptible power supply batteries provide at full load?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(3),
            question: "For how many hours do generator fuel tanks hold diesel for continuous operation?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(4),
            question: "What is the critical threshold for supply air temperature in the table?" },
        Q { doc_id: "cooling-operations", answerable: true, expected_page: Some(4),
            question: "What power usage effectiveness target is measured monthly?" },
        // Cooling operations: unanswerable.
        Q { doc_id: "cooling-operations", answerable: false, expected_page: None,
            question: "What chilled water temperature does the cafeteria kitchen maintain for office coils during lunch?" },
        Q { doc_id: "cooling-operations", answerable: false, expected_page: None,
            question: "How many parking spaces are reserved for visitors near the entrance?" },
        Q { doc_id: "cooling-operations", answerable: false, expected_page: None,
            question: "What discount does the employee stock purchase plan offer each quarter?" },
        // Water treatment: answerable.
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(1),
            question: "What do the intake screens remove from the raw water?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(1),
            question: "How long do flocculation basins mix the water slowly?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(2),
            question: "Below what turbidity do rapid gravity filters reduce the water?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(2),
            question: "How often does the filter backwash cycle run?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(3),
            question: "What free chlorine residual does chlorine dosing maintain in treated water?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(3),
            question: "What contact time does the contact tank provide before distribution?" },
        Q { doc_id: "water-treatment", answerable: true, expected_page: Some(4),
            question: "What pressure do distribution pumps maintain at the plant outlet?" },
        // Water treatment: unanswerable.
        Q { doc_id: "water-treatment", answerable: false, expected_page: None,
            question: "What free chlorine residual does the public swimming pool maintain in its water on weekends?" },
        Q { doc_id: "water-treatment", answerable: false, expected_page: None,
            question: "How many lifeguards supervise the public swimming pool on weekends?" },
        Q { doc_id: "water-treatment", answerable: false, expected_page: None,
            question: "Which bus route stops outside the main office reception?" },
        // Release operations: answerable.
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(1),
            question: "How much traffic does the canary deployment receive at the start of a production release?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(1),
            question: "When does the release proceed to full rollout?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(2),
            question: "How can risky changes be disabled without a new deployment using feature flags?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(3),
            question: "How quickly must the on call engineer acknowledge paging alerts?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(3),
            question: "Within how many business days is the post incident review published?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(4),
            question: "How long does rollback take to restore the previous release version?" },
        Q { doc_id: "release-operations", answerable: true, expected_page: Some(4),
            question: "When does the change freeze apply during each financial quarter?" },
        // Release operations: unanswerable.
        Q { doc_id: "release-operations", answerable: false, expected_page: None,
            question: "How much production traffic does the canary deployment receive from the Berlin office?" },
        Q { doc_id: "release-operations", answerable: false, expected_page: None,
            question: "How many vacation days do new employees receive in their first year?" },
        Q { doc_id: "release-operations", answerable: false, expected_page: None,
            question: "Which airline does the company use for conference travel bookings?" },
    ]
}

struct DocEngine {
    engine: AnswerEngine,
    pages: Vec<Page>,
}

fn build_engines() -> HashMap<&'static str, DocEngine> {
    let mut engines = HashMap::new();
    for (doc_id, text) in corpus_documents() {
        let pages = parse_paged_text(text, doc_id).expect("corpus document parses");
        let chunks = chunk_document(&pages, doc_id, 700, 1);
        let index = Bm25Index::new(chunks).expect("corpus document has chunks");
        let engine = AnswerEngine::new(Retriever::new(index), pages.clone());
        engines.insert(doc_id, DocEngine { engine, pages });
    }
    engines
}

#[derive(Debug, Clone)]
pub struct Gate {
    pub name: &'static str,
    pub value: f64,
    pub threshold: f64,
    pub passed: bool,
}

#[derive(Debug, Clone)]
pub struct EvaluationReport {
    pub documents: usize,
    pub total_questions: usize,
    pub answerable: usize,
    pub unanswerable: usize,
    pub recall_at_k: f64,
    pub k: usize,
    pub citation_precision: f64,
    pub citations_checked: usize,
    pub refusal_accuracy: f64,
    pub answered: usize,
    pub refused: usize,
    /// (coverage threshold, refusal accuracy) pairs.
    pub sweep: Vec<(f64, f64)>,
    pub best_threshold: f64,
    pub gates: Vec<Gate>,
}

impl EvaluationReport {
    pub fn passed(&self) -> bool {
        self.gates.iter().all(|gate| gate.passed)
    }
}

pub fn run_evaluation() -> EvaluationReport {
    let engines = build_engines();
    let questions = labeled_questions();
    let k = 3;

    let mut recall_hits = 0usize;
    let mut answerable = 0usize;
    let mut citations_checked = 0usize;
    let mut citations_verified = 0usize;
    let mut decisions_correct = 0usize;
    let mut answered = 0usize;
    let mut refused = 0usize;

    for labeled in &questions {
        let doc = &engines[labeled.doc_id];
        if labeled.answerable {
            answerable += 1;
            let retrieval = doc.engine.retriever().retrieve(labeled.question, k);
            if retrieval
                .results
                .iter()
                .any(|scored| Some(scored.chunk.page_number) == labeled.expected_page)
            {
                recall_hits += 1;
            }
        }
        let answer = doc.engine.ask(labeled.question);
        if answer.refused {
            refused += 1;
        } else {
            answered += 1;
        }
        if answer.refused != labeled.answerable {
            decisions_correct += 1;
        }
        for record in audit_answer(&answer, &doc.pages) {
            citations_checked += 1;
            if record.verified() {
                citations_verified += 1;
            }
        }
    }

    // Threshold sweep over the coverage gate, holding the other policy
    // values at their defaults. This is the calibration evidence for
    // the shipped default.
    let mut sweep = Vec::new();
    let mut threshold = 0.0;
    while threshold <= 0.9001 {
        let policy = RefusalPolicy {
            min_coverage: threshold,
            ..RefusalPolicy::default()
        };
        let correct = questions
            .iter()
            .filter(|labeled| {
                let answer = engines[labeled.doc_id]
                    .engine
                    .ask_with_policy(labeled.question, policy, 5);
                answer.refused != labeled.answerable
            })
            .count();
        sweep.push((threshold, correct as f64 / questions.len() as f64));
        threshold += 0.05;
    }
    // Lowest threshold achieving the best accuracy: when a band of
    // thresholds ties, the lower edge favours answering, and refusal
    // errors on answerable questions are the costlier kind for a user
    // who can see the citations either way.
    let best_accuracy = sweep.iter().map(|(_, acc)| *acc).fold(0.0, f64::max);
    let best_threshold = sweep
        .iter()
        .find(|(_, acc)| *acc == best_accuracy)
        .map(|(threshold, _)| *threshold)
        .unwrap_or(0.0);

    let recall_at_k = recall_hits as f64 / answerable as f64;
    let citation_precision = if citations_checked == 0 {
        1.0
    } else {
        citations_verified as f64 / citations_checked as f64
    };
    let refusal_accuracy = decisions_correct as f64 / questions.len() as f64;

    // Gates sit slightly below the achieved values so a real regression
    // fails the build while harmless jitter does not.
    let gates = vec![
        Gate {
            name: "recall@3",
            value: recall_at_k,
            threshold: 0.90,
            passed: recall_at_k >= 0.90,
        },
        Gate {
            name: "citation precision",
            value: citation_precision,
            threshold: 0.95,
            passed: citation_precision >= 0.95,
        },
        Gate {
            name: "refusal accuracy",
            value: refusal_accuracy,
            threshold: 0.90,
            passed: refusal_accuracy >= 0.90,
        },
    ];

    EvaluationReport {
        documents: engines.len(),
        total_questions: questions.len(),
        answerable,
        unanswerable: questions.len() - answerable,
        recall_at_k,
        k,
        citation_precision,
        citations_checked,
        refusal_accuracy,
        answered,
        refused,
        sweep,
        best_threshold,
        gates,
    }
}
