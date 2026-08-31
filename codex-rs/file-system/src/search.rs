use crate::WalkError;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use serde::Serialize;

/// Maximum number of search results accepted by the filesystem search API.
pub const MAX_FILE_SEARCH_RESULTS: usize = 1_000;
/// Maximum characters retained for one matching line excerpt.
pub const MAX_FILE_SEARCH_EXCERPT_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileSearchMode {
    Keyword,
    Regex,
    List,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileSearchCaseMode {
    Sensitive,
    Insensitive,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchOptions {
    pub mode: FileSearchMode,
    pub query: Option<String>,
    pub case_mode: Option<FileSearchCaseMode>,
    pub recursive: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub include_ignored: bool,
    pub max_results: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchMatch {
    pub path: PathUri,
    pub line_number: u64,
    pub excerpt: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchOutcome {
    pub files: Vec<PathUri>,
    pub matches: Vec<FileSearchMatch>,
    pub skipped_binary_files: usize,
    pub skipped_unreadable_entries: usize,
    pub errors: Vec<WalkError>,
    pub truncated: bool,
}
