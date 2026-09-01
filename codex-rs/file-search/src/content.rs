use codex_file_system::FileSearchCaseMode;
use codex_file_system::FileSearchMatch;
use codex_file_system::FileSearchMode;
use codex_file_system::FileSearchOptions;
use codex_file_system::FileSearchOutcome;
use codex_file_system::MAX_FILE_SEARCH_EXCERPT_CHARS;
use codex_file_system::MAX_FILE_SEARCH_RESULTS;
use codex_file_system::WalkError;
use codex_utils_path_uri::PathUri;
use globset::Glob;
use globset::GlobSet;
use globset::GlobSetBuilder;
use ignore::WalkBuilder;
use regex::Regex;
use regex::RegexBuilder;
use serde::Serialize;
use std::fs::File;
use std::io;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

const MAX_ENTRIES_VISITED: usize = 100_000;
const MAX_LINE_BYTES: u64 = 1024 * 1024;
const MAX_RECORDED_ERRORS: usize = 2;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const RESPONSE_ENVELOPE_OVERHEAD_BYTES: usize = 512;

pub fn search_files(
    root: &Path,
    options: &FileSearchOptions,
    cancelled: &CancellationToken,
) -> io::Result<FileSearchOutcome> {
    validate_options(options)?;
    let metadata = std::fs::metadata(root)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file search path must be a directory",
        ));
    }

    let include = build_glob_set(&options.include)?;
    let exclude = build_glob_set(&options.exclude)?;
    let matcher = build_matcher(options)?;
    let mut outcome = FileSearchOutcome::default();
    let (mut paths, walk_truncated) = collect_paths(
        root,
        options,
        cancelled,
        MAX_ENTRIES_VISITED,
        &mut outcome.errors,
        &mut outcome.skipped_unreadable_entries,
    )?;
    outcome.truncated = walk_truncated;
    paths.retain(|path| path_selected(root, path, include.as_ref(), exclude.as_ref()));
    paths.sort_by_cached_key(|path| normalized_relative_path(root, path));
    let mut response_bytes = RESPONSE_ENVELOPE_OVERHEAD_BYTES;
    for error in &outcome.errors {
        response_bytes = response_bytes.saturating_add(serialized_item_bytes(error)?);
    }

    if options.mode == FileSearchMode::List {
        outcome.truncated |= paths.len() > options.max_results;
        for path in paths.into_iter().take(options.max_results) {
            let path = path_uri(&path)?;
            let item_bytes = serialized_item_bytes(&path)?;
            if response_bytes.saturating_add(item_bytes) > MAX_RESPONSE_BYTES {
                outcome.truncated = true;
                break;
            }
            response_bytes += item_bytes;
            outcome.files.push(path);
        }
        return Ok(outcome);
    }

    let Some(matcher) = matcher else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "search mode did not produce a matcher",
        ));
    };
    for path in paths {
        check_cancelled(cancelled)?;
        let remaining_results = options.max_results.saturating_sub(outcome.matches.len());
        let file_matches = match search_one_file(
            &path,
            &matcher,
            cancelled,
            remaining_results.saturating_add(1),
        ) {
            Ok(FileSearchFileOutcome::Matches(matches)) => matches,
            Ok(FileSearchFileOutcome::Binary) => {
                outcome.skipped_binary_files += 1;
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                outcome.skipped_unreadable_entries += 1;
                if outcome.errors.len() < MAX_RECORDED_ERRORS {
                    let error = WalkError {
                        path: path_uri(&path)?,
                        message: error.to_string(),
                    };
                    let item_bytes = serialized_item_bytes(&error)?;
                    if response_bytes.saturating_add(item_bytes) > MAX_RESPONSE_BYTES {
                        outcome.truncated = true;
                        return Ok(outcome);
                    }
                    response_bytes += item_bytes;
                    outcome.errors.push(error);
                }
                continue;
            }
        };
        for (index, (line_number, excerpt)) in file_matches.into_iter().enumerate() {
            if index == remaining_results {
                outcome.truncated = true;
                return Ok(outcome);
            }
            let item = FileSearchMatch {
                path: path_uri(&path)?,
                line_number,
                excerpt,
            };
            let item_bytes = serialized_item_bytes(&item)?;
            if response_bytes.saturating_add(item_bytes) > MAX_RESPONSE_BYTES {
                outcome.truncated = true;
                return Ok(outcome);
            }
            response_bytes += item_bytes;
            outcome.matches.push(item);
        }
    }
    Ok(outcome)
}

fn serialized_item_bytes(item: &impl Serialize) -> io::Result<usize> {
    serde_json::to_vec(item)
        .map(|serialized| serialized.len().saturating_add(1))
        .map_err(io::Error::other)
}

fn validate_options(options: &FileSearchOptions) -> io::Result<()> {
    if options.max_results == 0 || options.max_results > MAX_FILE_SEARCH_RESULTS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("max_results must be between 1 and {MAX_FILE_SEARCH_RESULTS}"),
        ));
    }
    match options.mode {
        FileSearchMode::Keyword | FileSearchMode::Regex => {
            if options.query.as_deref().is_none_or(str::is_empty) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "query is required for keyword and regex search",
                ));
            }
            if options.case_mode.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "case_mode is required for keyword and regex search",
                ));
            }
        }
        FileSearchMode::List => {
            if options.query.is_some() || options.case_mode.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "query and case_mode are not valid for list mode",
                ));
            }
        }
    }
    Ok(())
}

fn build_matcher(options: &FileSearchOptions) -> io::Result<Option<Regex>> {
    let Some(query) = options.query.as_deref() else {
        return Ok(None);
    };
    let pattern = match options.mode {
        FileSearchMode::Keyword => regex::escape(query),
        FileSearchMode::Regex => query.to_string(),
        FileSearchMode::List => return Ok(None),
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(options.case_mode == Some(FileSearchCaseMode::Insensitive))
        .build()
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn build_glob_set(patterns: &[String]) -> io::Result<Option<GlobSet>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            Glob::new(pattern)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?,
        );
    }
    builder
        .build()
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn collect_paths(
    root: &Path,
    options: &FileSearchOptions,
    cancelled: &CancellationToken,
    max_entries: usize,
    errors: &mut Vec<WalkError>,
    skipped_unreadable_entries: &mut usize,
) -> io::Result<(Vec<PathBuf>, bool)> {
    let mut builder = WalkBuilder::new(root);
    builder.follow_links(false);
    builder.max_depth((!options.recursive).then_some(1));
    if options.include_ignored {
        builder
            .hidden(false)
            .ignore(false)
            .git_ignore(false)
            .git_global(false)
            .git_exclude(false)
            .parents(false);
    } else {
        builder.add_custom_ignore_filename(".rgignore");
    }

    let mut paths = Vec::new();
    let mut truncated = false;
    for (index, entry) in builder.build().enumerate() {
        check_cancelled(cancelled)?;
        if index == max_entries {
            truncated = true;
            break;
        }
        match entry {
            Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => {
                paths.push(entry.into_path());
            }
            Ok(_) => {}
            Err(error) => {
                *skipped_unreadable_entries += 1;
                if errors.len() < MAX_RECORDED_ERRORS {
                    errors.push(WalkError {
                        path: path_uri(root)?,
                        message: error.to_string(),
                    });
                }
            }
        }
    }
    Ok((paths, truncated))
}

fn path_selected(
    root: &Path,
    path: &Path,
    include: Option<&GlobSet>,
    exclude: Option<&GlobSet>,
) -> bool {
    let relative = normalized_relative_path(root, path);
    include.is_none_or(|set| set.is_match(&relative))
        && !exclude.is_some_and(|set| set.is_match(&relative))
}

fn normalized_relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

enum FileSearchFileOutcome {
    Matches(Vec<(u64, String)>),
    Binary,
}

fn search_one_file(
    path: &Path,
    matcher: &Regex,
    cancelled: &CancellationToken,
    max_matches: usize,
) -> io::Result<FileSearchFileOutcome> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut matches = Vec::new();
    let mut line = Vec::new();
    let mut line_number = 0u64;
    loop {
        check_cancelled(cancelled)?;
        line.clear();
        let read = reader
            .by_ref()
            .take(MAX_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if read as u64 > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("line exceeds {MAX_LINE_BYTES} byte search limit"),
            ));
        }
        line_number += 1;
        if line.contains(&0) {
            return Ok(FileSearchFileOutcome::Binary);
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            return Ok(FileSearchFileOutcome::Binary);
        };
        let text = text.trim_end_matches(['\r', '\n']);
        if let Some(found) = matcher.find(text) {
            matches.push((
                line_number,
                excerpt_around_match(text, found.start(), found.end()),
            ));
            if matches.len() == max_matches {
                break;
            }
        }
    }
    Ok(FileSearchFileOutcome::Matches(matches))
}

fn excerpt_around_match(text: &str, match_start: usize, match_end: usize) -> String {
    let chars = text.chars().collect::<Vec<_>>();
    if chars.len() <= MAX_FILE_SEARCH_EXCERPT_CHARS {
        return text.to_string();
    }
    let match_start = text[..match_start].chars().count();
    let match_end = text[..match_end].chars().count();
    let content_chars = MAX_FILE_SEARCH_EXCERPT_CHARS.saturating_sub(2);
    let match_center = match_start + match_end.saturating_sub(match_start) / 2;
    let start = match_center.saturating_sub(content_chars / 2);
    let end = (start + content_chars).min(chars.len());
    let start = end.saturating_sub(content_chars);
    let mut excerpt = String::new();
    if start > 0 {
        excerpt.push('…');
    }
    excerpt.extend(chars[start..end].iter());
    if end < chars.len() {
        excerpt.push('…');
    }
    excerpt
}

fn path_uri(path: &Path) -> io::Result<PathUri> {
    PathUri::from_host_native_path(path)
}

fn check_cancelled(cancelled: &CancellationToken) -> io::Result<()> {
    if cancelled.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "file search cancelled",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
