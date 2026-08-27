use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolSpec;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(crate) struct SearchFileToolOptions {
    pub(crate) include_environment_id: bool,
}

pub(crate) fn create_search_file_tool(options: SearchFileToolOptions) -> ToolSpec {
    let mut properties = BTreeMap::from([
        (
            "mode".to_string(),
            JsonSchema::string_enum(
                vec![json!("keyword"), json!("regex"), json!("list")],
                Some("Operation to perform.".to_string()),
            ),
        ),
        (
            "path".to_string(),
            JsonSchema::string(Some("Directory to search.".to_string())),
        ),
        (
            "query".to_string(),
            JsonSchema::string(Some(
                "Required for keyword and regex modes; invalid for list mode.".to_string(),
            )),
        ),
        (
            "case_mode".to_string(),
            JsonSchema::string_enum(
                vec![json!("sensitive"), json!("insensitive")],
                Some("Required for keyword and regex modes; invalid for list mode.".to_string()),
            ),
        ),
        (
            "recursive".to_string(),
            JsonSchema::boolean(Some(
                "Whether to search recursively. Defaults to true.".to_string(),
            )),
        ),
        (
            "include".to_string(),
            JsonSchema::array(
                JsonSchema::string(None),
                Some("Optional glob patterns for paths to include.".to_string()),
            ),
        ),
        (
            "exclude".to_string(),
            JsonSchema::array(
                JsonSchema::string(None),
                Some("Optional glob patterns for paths to exclude; exclusions win.".to_string()),
            ),
        ),
        (
            "include_ignored".to_string(),
            JsonSchema::boolean(Some(
                "Include hidden and ignored files. Defaults to false.".to_string(),
            )),
        ),
        (
            "max_results".to_string(),
            JsonSchema::integer(Some(
                "Maximum results from 1 to 1000. Defaults to 100 matches or 200 files.".to_string(),
            )),
        ),
    ]);
    if options.include_environment_id {
        properties.insert(
            "environment_id".to_string(),
            JsonSchema::string(Some(
                "Environment id from <environment_context>. Omit to use the primary environment."
                    .to_string(),
            )),
        );
    }

    ToolSpec::Function(ResponsesApiTool {
        name: "search_file".to_string(),
        description: "Search file contents with a literal keyword or regular expression, or list files. Results are grouped by common path prefixes and bounded for compact model context."
            .to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["mode".to_string(), "path".to_string()]),
            Some(false.into()),
        ),
        output_schema: Some(json!({
            "type": "string",
            "description": "Compact path tree with matching lines or listed files."
        })),
    })
}

#[cfg(test)]
#[path = "search_file_spec_tests.rs"]
mod tests;
