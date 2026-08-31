use super::*;
use codex_file_system::FileSearchCaseMode;
use codex_file_system::FileSearchMode;
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;

fn options(mode: FileSearchMode) -> FileSearchOptions {
    FileSearchOptions {
        mode,
        query: None,
        case_mode: None,
        recursive: true,
        include: Vec::new(),
        exclude: Vec::new(),
        include_ignored: false,
        max_results: 100,
    }
}

fn relative_paths(root: &PathUri, outcome: &FileSearchOutcome) -> Vec<String> {
    outcome
        .files
        .iter()
        .map(|path| path.relative_path_from(root).expect("descendant path"))
        .collect()
}

#[test]
fn keyword_and_regex_search_respect_case_mode() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(temp.path().join("sample.txt"), "Alpha\nalpha\nbeta-42\n")?;
    let mut keyword = options(FileSearchMode::Keyword);
    keyword.query = Some("alpha".to_string());
    keyword.case_mode = Some(FileSearchCaseMode::Sensitive);

    let sensitive = search_files(temp.path(), &keyword, &CancellationToken::new())?;
    assert_eq!(
        sensitive
            .matches
            .iter()
            .map(|item| (item.line_number, item.excerpt.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, "alpha")]
    );

    keyword.case_mode = Some(FileSearchCaseMode::Insensitive);
    let insensitive = search_files(temp.path(), &keyword, &CancellationToken::new())?;
    assert_eq!(
        insensitive
            .matches
            .iter()
            .map(|item| item.line_number)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );

    let mut regex = options(FileSearchMode::Regex);
    regex.query = Some(r"beta-\d+".to_string());
    regex.case_mode = Some(FileSearchCaseMode::Sensitive);
    let regex_outcome = search_files(temp.path(), &regex, &CancellationToken::new())?;
    assert_eq!(regex_outcome.matches[0].excerpt, "beta-42");
    Ok(())
}

#[test]
fn keyword_is_literal_and_invalid_patterns_fail() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(temp.path().join("sample.txt"), "a+b\naaab\n")?;
    let mut keyword = options(FileSearchMode::Keyword);
    keyword.query = Some("a+b".to_string());
    keyword.case_mode = Some(FileSearchCaseMode::Sensitive);
    let outcome = search_files(temp.path(), &keyword, &CancellationToken::new())?;
    assert_eq!(outcome.matches.len(), 1);
    assert_eq!(outcome.matches[0].excerpt, "a+b");

    let mut regex = options(FileSearchMode::Regex);
    regex.query = Some("[".to_string());
    regex.case_mode = Some(FileSearchCaseMode::Sensitive);
    assert_eq!(
        search_files(temp.path(), &regex, &CancellationToken::new())
            .expect_err("invalid regex")
            .kind(),
        io::ErrorKind::InvalidInput
    );

    let mut list = options(FileSearchMode::List);
    list.include = vec!["[".to_string()];
    assert_eq!(
        search_files(temp.path(), &list, &CancellationToken::new())
            .expect_err("invalid glob")
            .kind(),
        io::ErrorKind::InvalidInput
    );
    Ok(())
}

#[test]
fn list_respects_recursion_globs_and_ignore_overrides() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::create_dir_all(temp.path().join("nested"))?;
    fs::create_dir_all(temp.path().join(".git/info"))?;
    fs::write(temp.path().join("root.rs"), "")?;
    fs::write(temp.path().join("ignored.rs"), "")?;
    fs::write(temp.path().join(".hidden.rs"), "")?;
    fs::write(temp.path().join("git-ignored.rs"), "")?;
    fs::write(temp.path().join("git-excluded.rs"), "")?;
    fs::write(temp.path().join("nested/keep.rs"), "")?;
    fs::write(temp.path().join("nested/drop.rs"), "")?;
    fs::write(temp.path().join(".ignore"), "ignored.rs\n")?;
    fs::write(temp.path().join(".gitignore"), "git-ignored.rs\n")?;
    fs::write(temp.path().join(".git/info/exclude"), "git-excluded.rs\n")?;
    fs::write(temp.path().join(".rgignore"), "nested/keep.rs\n")?;
    let root = PathUri::from_host_native_path(temp.path())?;
    let mut list = options(FileSearchMode::List);
    list.include = vec!["*.rs".to_string()];
    list.exclude = vec!["**/drop.rs".to_string()];

    let recursive = search_files(temp.path(), &list, &CancellationToken::new())?;
    assert_eq!(relative_paths(&root, &recursive), vec!["root.rs"]);

    list.recursive = false;
    let shallow = search_files(temp.path(), &list, &CancellationToken::new())?;
    assert_eq!(relative_paths(&root, &shallow), vec!["root.rs"]);

    list.recursive = true;
    list.include.clear();
    list.include_ignored = true;
    let ignored = search_files(temp.path(), &list, &CancellationToken::new())?;
    let ignored_paths = relative_paths(&root, &ignored);
    for expected in [
        ".hidden.rs",
        "git-excluded.rs",
        "git-ignored.rs",
        "ignored.rs",
        "nested/keep.rs",
    ] {
        assert!(
            ignored_paths.iter().any(|path| path == expected),
            "include_ignored should restore {expected}"
        );
    }
    Ok(())
}

#[test]
fn binary_files_and_result_limits_are_reported() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(temp.path().join("binary.bin"), b"needle\0tail")?;
    let text = format!(
        "needle\nneedle\n{}",
        "x".repeat(MAX_LINE_BYTES as usize + 1)
    );
    fs::write(temp.path().join("text.txt"), text)?;
    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("needle".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);
    search.max_results = 1;

    let outcome = search_files(temp.path(), &search, &CancellationToken::new())?;
    assert_eq!(outcome.skipped_binary_files, 1);
    assert_eq!(outcome.matches.len(), 1);
    assert!(outcome.truncated);
    Ok(())
}

#[test]
fn traversal_limit_counts_directories() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::create_dir_all(temp.path().join("nested"))?;
    fs::write(temp.path().join("nested/file.txt"), "")?;
    let list = options(FileSearchMode::List);
    let mut errors = Vec::new();
    let mut skipped_unreadable_entries = 0;

    let (paths, truncated) = collect_paths(
        temp.path(),
        &list,
        &CancellationToken::new(),
        1,
        &mut errors,
        &mut skipped_unreadable_entries,
    )?;

    assert!(paths.is_empty());
    assert!(truncated);
    assert!(errors.is_empty());
    assert_eq!(skipped_unreadable_entries, 0);
    Ok(())
}

#[test]
fn list_limit_and_cancellation_are_reported() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(temp.path().join("a.txt"), "")?;
    fs::write(temp.path().join("b.txt"), "")?;
    let mut list = options(FileSearchMode::List);
    list.max_results = 1;
    let outcome = search_files(temp.path(), &list, &CancellationToken::new())?;
    assert_eq!(outcome.files.len(), 1);
    assert!(outcome.truncated);

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        search_files(temp.path(), &list, &cancelled)
            .expect_err("cancelled search")
            .kind(),
        io::ErrorKind::Interrupted
    );
    Ok(())
}

#[test]
fn content_search_stops_when_cancelled_in_flight() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(temp.path().join("large.txt"), "hay\n".repeat(4_000_000))?;
    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("needle".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);
    let cancelled = CancellationToken::new();
    let cancel_from_thread = cancelled.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1));
        cancel_from_thread.cancel();
    });

    let result = search_files(temp.path(), &search, &cancelled);
    canceller.join().expect("cancellation thread");

    assert_eq!(
        result
            .expect_err("in-flight search should be cancelled")
            .kind(),
        io::ErrorKind::Interrupted
    );
    Ok(())
}

#[test]
fn long_excerpt_keeps_the_match_and_is_bounded() -> io::Result<()> {
    let temp = TempDir::new()?;
    let line = format!("{}needle{}", "界".repeat(400), "文".repeat(400));
    fs::write(temp.path().join("long.txt"), line)?;
    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("needle".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);

    let outcome = search_files(temp.path(), &search, &CancellationToken::new())?;
    let excerpt = &outcome.matches[0].excerpt;
    assert!(excerpt.contains("needle"));
    assert!(excerpt.chars().count() <= MAX_FILE_SEARCH_EXCERPT_CHARS);
    Ok(())
}

#[cfg(unix)]
#[test]
fn directory_symlinks_are_not_followed_and_unreadable_files_are_summarized() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new()?;
    let outside = TempDir::new()?;
    fs::write(outside.path().join("outside.txt"), "needle")?;
    std::os::unix::fs::symlink(outside.path(), temp.path().join("linked"))?;
    let unreadable = temp.path().join("unreadable.txt");
    fs::write(&unreadable, "needle")?;
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000))?;

    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("needle".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);
    let outcome = search_files(temp.path(), &search, &CancellationToken::new());
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600))?;
    let outcome = outcome?;

    assert!(outcome.matches.is_empty());
    assert_eq!(outcome.errors.len(), 1);
    Ok(())
}

#[test]
fn oversized_lines_are_bounded_as_recoverable_errors() -> io::Result<()> {
    let temp = TempDir::new()?;
    fs::write(
        temp.path().join("oversized.txt"),
        vec![b'a'; MAX_LINE_BYTES as usize + 1],
    )?;
    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("a".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);

    let outcome = search_files(temp.path(), &search, &CancellationToken::new())?;
    assert!(outcome.matches.is_empty());
    assert_eq!(outcome.errors.len(), 1);
    Ok(())
}

#[test]
fn structured_response_has_a_hard_byte_limit() -> io::Result<()> {
    let temp = TempDir::new()?;
    let line = format!("x{}\n", "\u{1}".repeat(MAX_FILE_SEARCH_EXCERPT_CHARS - 1));
    fs::write(
        temp.path().join("many.txt"),
        line.repeat(MAX_FILE_SEARCH_RESULTS),
    )?;
    let mut search = options(FileSearchMode::Keyword);
    search.query = Some("x".to_string());
    search.case_mode = Some(FileSearchCaseMode::Sensitive);
    search.max_results = MAX_FILE_SEARCH_RESULTS;

    let outcome = search_files(temp.path(), &search, &CancellationToken::new())?;
    assert!(outcome.truncated);
    assert!(outcome.matches.len() < MAX_FILE_SEARCH_RESULTS);
    assert!(
        serde_json::to_vec(&outcome)
            .map_err(io::Error::other)?
            .len()
            <= MAX_RESPONSE_BYTES
    );
    Ok(())
}
