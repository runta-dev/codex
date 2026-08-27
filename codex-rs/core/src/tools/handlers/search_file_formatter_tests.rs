use super::*;
use codex_exec_server::FileSearchMatch;
use codex_exec_server::WalkError;
use pretty_assertions::assert_eq;

fn root() -> PathUri {
    PathUri::parse("file:///repo").expect("path URI")
}

#[test]
fn groups_common_path_prefixes_and_matching_lines() {
    let root = root();
    let outcome = FileSearchOutcome {
        matches: vec![
            FileSearchMatch {
                path: root.join("src/core/a.rs").expect("path URI"),
                line_number: 4,
                excerpt: "first match".to_string(),
            },
            FileSearchMatch {
                path: root.join("src/core/b.rs").expect("path URI"),
                line_number: 9,
                excerpt: "second match".to_string(),
            },
        ],
        ..Default::default()
    };

    assert_eq!(
        format_search_file_output(&root, &outcome),
        "/repo/\n  src/core/\n    a.rs\n      4: first match\n    b.rs\n      9: second match\n"
    );
}

#[test]
fn groups_windows_path_prefixes() {
    let root = PathUri::parse("file:///C:/repo").expect("path URI");
    let outcome = FileSearchOutcome {
        files: vec![
            root.join(r"src\core\a.rs").expect("path URI"),
            root.join(r"src\core\b.rs").expect("path URI"),
        ],
        ..Default::default()
    };

    assert_eq!(
        format_search_file_output(&root, &outcome),
        "C:\\repo\\\n  src/core/\n    a.rs\n    b.rs\n"
    );
}

#[test]
fn reports_empty_results_and_recoverable_skips() {
    let root = root();
    let outcome = FileSearchOutcome {
        skipped_binary_files: 2,
        errors: vec![WalkError {
            path: root.join("private").expect("path URI"),
            message: "denied".to_string(),
        }],
        skipped_unreadable_entries: 1,
        truncated: true,
        ..Default::default()
    };

    assert_eq!(
        format_search_file_output(&root, &outcome),
        "No results under /repo.\n[skipped 2 binary files]\n[skipped 1 unreadable entries]\n[results truncated by executor limits]\n"
    );
}

#[test]
fn enforces_model_safe_output_limit() {
    let root = root();
    let outcome = FileSearchOutcome {
        matches: (0..100)
            .map(|line_number| FileSearchMatch {
                path: root.join("large.rs").expect("path URI"),
                line_number,
                excerpt: "x".repeat(300),
            })
            .collect(),
        ..Default::default()
    };

    let output = format_search_file_output(&root, &outcome);
    assert!(output.len() <= MAX_OUTPUT_BYTES);
    assert!(output.ends_with(TRUNCATION_MARKER));
}

#[test]
fn enforces_model_safe_error_limit() {
    let output = format_search_file_error("x".repeat(MAX_OUTPUT_BYTES * 2));

    assert!(output.len() <= MAX_OUTPUT_BYTES);
    assert!(output.ends_with(TRUNCATION_MARKER));
}
