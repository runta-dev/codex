use codex_exec_server::FileSearchMatch;
use codex_exec_server::FileSearchOutcome;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::approx_bytes_for_tokens;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::truncate_text;
use codex_utils_path_uri::PathConvention;
use codex_utils_path_uri::PathUri;
use std::collections::BTreeMap;

const MAX_OUTPUT_TOKENS: usize = 10_000;
const TRUNCATION_MARKER: &str =
    "\n[output truncated at 10K tokens; narrow the search or raise specificity]\n";

#[derive(Default)]
struct TreeNode {
    directories: BTreeMap<String, TreeNode>,
    files: BTreeMap<String, Vec<(u64, String)>>,
}

pub(crate) fn format_search_file_output(root: &PathUri, outcome: &FileSearchOutcome) -> String {
    let mut tree = TreeNode::default();
    for path in &outcome.files {
        insert_file(&mut tree, relative_components(root, path), None);
    }
    for FileSearchMatch {
        path,
        line_number,
        excerpt,
    } in &outcome.matches
    {
        insert_file(
            &mut tree,
            relative_components(root, path),
            Some((*line_number, excerpt.clone())),
        );
    }

    let result_count = outcome.files.len() + outcome.matches.len();
    let mut output = String::new();
    if result_count == 0 {
        output.push_str("No results under ");
        output.push_str(&root.inferred_native_path_string());
        output.push_str(".\n");
    } else {
        let root_path = root.inferred_native_path_string();
        let separator = match root.infer_path_convention() {
            Some(PathConvention::Windows) => '\\',
            Some(PathConvention::Posix) | None => '/',
        };
        output.push_str(&root_path);
        if !root_path.ends_with(separator) {
            output.push(separator);
        }
        output.push('\n');
        render_node(&tree, 1, &mut output);
    }
    if outcome.skipped_binary_files > 0 {
        output.push_str(&format!(
            "[skipped {} binary files]\n",
            outcome.skipped_binary_files
        ));
    }
    if outcome.skipped_unreadable_entries > 0 {
        output.push_str(&format!(
            "[skipped {} unreadable entries]\n",
            outcome.skipped_unreadable_entries
        ));
    }
    if outcome.truncated {
        output.push_str("[results truncated by executor limits]\n");
    }
    truncate_search_file_output(output)
}

pub(crate) fn format_search_file_error(error: impl Into<String>) -> String {
    truncate_search_file_output(error.into())
}

fn relative_components(root: &PathUri, path: &PathUri) -> Vec<String> {
    let relative = path
        .relative_path_from(root)
        .unwrap_or_else(|| path.basename().unwrap_or_else(|| path.to_string()));
    let separator = match path.infer_path_convention() {
        Some(PathConvention::Posix) | None => '/',
        Some(PathConvention::Windows) => '\\',
    };
    relative
        .split(separator)
        .filter(|component| !component.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn insert_file(
    root: &mut TreeNode,
    mut components: Vec<String>,
    file_match: Option<(u64, String)>,
) {
    let Some(file_name) = components.pop() else {
        return;
    };
    let mut node = root;
    for component in components {
        node = node.directories.entry(component).or_default();
    }
    let matches = node.files.entry(file_name).or_default();
    if let Some(file_match) = file_match {
        matches.push(file_match);
    }
}

fn render_node(node: &TreeNode, depth: usize, output: &mut String) {
    let mut directories = node.directories.iter().collect::<Vec<_>>();
    directories.sort_by(|(left, _), (right, _)| {
        left.bytes()
            .chain(std::iter::once(b'/'))
            .cmp(right.bytes().chain(std::iter::once(b'/')))
    });
    let mut directories = directories.into_iter().peekable();
    let mut files = node.files.iter().peekable();
    while directories.peek().is_some() || files.peek().is_some() {
        let render_directory = match (directories.peek(), files.peek()) {
            (Some((directory, _)), Some((file, _))) => directory
                .bytes()
                .chain(std::iter::once(b'/'))
                .cmp(file.bytes())
                .is_le(),
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if render_directory {
            let Some((directory, child)) = directories.next() else {
                unreachable!("directory iterator was checked above");
            };
            let (collapsed, child) = collapse_directory(directory, child);
            push_indent(output, depth);
            output.push_str(&collapsed);
            output.push_str("/\n");
            render_node(child, depth + 1, output);
        } else {
            let Some((file, matches)) = files.next() else {
                unreachable!("file iterator was checked above");
            };
            push_indent(output, depth);
            output.push_str(file);
            output.push('\n');
            for (line_number, excerpt) in matches {
                push_indent(output, depth + 1);
                output.push_str(&format!("{line_number}: {excerpt}\n"));
            }
        }
    }
}

fn collapse_directory<'a>(directory: &str, mut node: &'a TreeNode) -> (String, &'a TreeNode) {
    let mut collapsed = directory.to_string();
    while node.files.is_empty() && node.directories.len() == 1 {
        let Some((next, child)) = node.directories.first_key_value() else {
            break;
        };
        collapsed.push('/');
        collapsed.push_str(next);
        node = child;
    }
    (collapsed, node)
}

fn push_indent(output: &mut String, depth: usize) {
    for _ in 0..depth {
        output.push_str("  ");
    }
}

fn truncate_search_file_output(mut output: String) -> String {
    if approx_token_count(&output) <= MAX_OUTPUT_TOKENS {
        return output;
    }
    let content_token_budget =
        MAX_OUTPUT_TOKENS.saturating_sub(approx_token_count(TRUNCATION_MARKER));
    output = truncate_text(&output, TruncationPolicy::Tokens(content_token_budget));
    let content_byte_budget = approx_bytes_for_tokens(content_token_budget);
    if output.len() > content_byte_budget {
        let mut boundary = content_byte_budget;
        while !output.is_char_boundary(boundary) {
            boundary -= 1;
        }
        output.truncate(boundary);
    }
    output.push_str(TRUNCATION_MARKER);
    output
}

#[cfg(test)]
#[path = "search_file_formatter_tests.rs"]
mod tests;
