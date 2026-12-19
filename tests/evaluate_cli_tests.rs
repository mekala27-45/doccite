use doccite::evaluate::{corpus_documents, labeled_questions, run_evaluation};

#[test]
fn corpus_meets_size_floor() {
    assert!(corpus_documents().len() >= 3);
    let questions = labeled_questions();
    assert!(questions.len() >= 24);
    assert!(questions.iter().any(|q| !q.answerable));
    assert!(questions.iter().any(|q| q.answerable));
}

#[test]
fn evaluation_gates_pass() {
    let report = run_evaluation();
    assert!(report.passed(), "gates: {:?}", report.gates);
    assert!(report.recall_at_k >= 0.90);
    assert!(report.citation_precision >= 0.95);
    assert!(report.refusal_accuracy >= 0.90);
    assert_eq!(report.answered + report.refused, report.total_questions);
}

#[test]
fn sweep_covers_threshold_range_and_finds_a_best() {
    let report = run_evaluation();
    assert!(report.sweep.len() >= 10);
    assert!(report.best_threshold >= 0.0 && report.best_threshold <= 0.9);
    let best_accuracy = report
        .sweep
        .iter()
        .map(|(_, accuracy)| *accuracy)
        .fold(0.0, f64::max);
    // The shipped default sits in the best band of the sweep.
    assert!(report.refusal_accuracy >= best_accuracy - f64::EPSILON);
}

#[test]
fn cli_demo_and_eval_exit_zero() {
    assert_eq!(doccite::cli::run(vec!["demo".to_string()]), 0);
    assert_eq!(doccite::cli::run(vec!["eval".to_string()]), 0);
}

#[test]
fn cli_rejects_unknown_command() {
    assert_eq!(doccite::cli::run(vec!["frobnicate".to_string()]), 2);
}

#[test]
fn cli_ask_missing_flags_is_usage_error() {
    assert_eq!(doccite::cli::run(vec!["ask".to_string()]), 2);
}
