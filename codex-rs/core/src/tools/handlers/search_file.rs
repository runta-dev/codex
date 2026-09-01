use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::handlers::resolve_tool_environment;
use crate::tools::handlers::search_file_formatter::format_search_file_error;
use crate::tools::handlers::search_file_formatter::format_search_file_output;
use crate::tools::handlers::search_file_spec::SearchFileToolOptions;
use crate::tools::handlers::search_file_spec::create_search_file_tool;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_exec_server::FileSearchCaseMode;
use codex_exec_server::FileSearchMode;
use codex_exec_server::FileSearchOptions;
use codex_file_system::MAX_FILE_SEARCH_RESULTS;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;

const DEFAULT_SEARCH_RESULTS: usize = 100;
const DEFAULT_LIST_RESULTS: usize = 200;

pub(crate) struct SearchFileHandler {
    options: SearchFileToolOptions,
}

impl SearchFileHandler {
    pub(crate) fn new(options: SearchFileToolOptions) -> Self {
        Self { options }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SearchFileModeArg {
    Keyword,
    Regex,
    List,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SearchFileCaseModeArg {
    Sensitive,
    Insensitive,
}

#[derive(Deserialize)]
struct SearchFileArgs {
    mode: SearchFileModeArg,
    path: String,
    query: Option<String>,
    case_mode: Option<SearchFileCaseModeArg>,
    #[serde(default = "default_recursive")]
    recursive: bool,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    include_ignored: bool,
    max_results: Option<usize>,
    environment_id: Option<String>,
}

fn default_recursive() -> bool {
    true
}

impl ToolExecutor<ToolInvocation> for SearchFileHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("search_file")
    }

    fn spec(&self) -> ToolSpec {
        create_search_file_tool(self.options)
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let ToolPayload::Function { arguments } = &invocation.payload else {
                return Err(FunctionCallError::RespondToModel(
                    "search_file handler received unsupported payload".to_string(),
                ));
            };
            let args: SearchFileArgs =
                parse_arguments(arguments).map_err(bound_model_visible_error)?;
            let options = validated_options(&args).map_err(bound_model_visible_error)?;
            let Some(environment) = resolve_tool_environment(
                &invocation.step_context.environments,
                args.environment_id.as_deref(),
            )
            .map_err(bound_model_visible_error)?
            else {
                return Err(FunctionCallError::RespondToModel(
                    "search_file is unavailable in this session".to_string(),
                ));
            };
            if !environment.file_search_supported {
                return Err(model_visible_error(format!(
                    "search_file is not supported by environment `{}`",
                    environment.selection.environment_id
                )));
            }
            let path = environment.cwd().join(&args.path).map_err(|error| {
                model_visible_error(format!(
                    "unable to resolve search path `{}` against environment cwd `{}`: {error}",
                    args.path,
                    environment.cwd()
                ))
            })?;
            let sandbox = environment.sandbox_context(/*additional_permissions*/ None);
            let outcome = environment
                .environment
                .get_filesystem()
                .search(&path, options, Some(&sandbox))
                .await
                .map_err(|error| model_visible_error(error.to_string()))?;
            Ok(boxed_tool_output(FunctionToolOutput::from_text(
                format_search_file_output(&path, &outcome),
                Some(true),
            )))
        })
    }
}

fn model_visible_error(message: impl Into<String>) -> FunctionCallError {
    FunctionCallError::RespondToModel(format_search_file_error(message))
}

fn bound_model_visible_error(error: FunctionCallError) -> FunctionCallError {
    match error {
        FunctionCallError::RespondToModel(message) => model_visible_error(message),
        FunctionCallError::Fatal(message) => FunctionCallError::Fatal(message),
    }
}

fn validated_options(args: &SearchFileArgs) -> Result<FileSearchOptions, FunctionCallError> {
    let (mode, query, case_mode, default_max_results) = match args.mode {
        SearchFileModeArg::Keyword | SearchFileModeArg::Regex => {
            let query = args
                .query
                .clone()
                .filter(|query| !query.is_empty())
                .ok_or_else(|| {
                    FunctionCallError::RespondToModel(
                        "query is required for keyword and regex modes".to_string(),
                    )
                })?;
            let case_mode = args.case_mode.ok_or_else(|| {
                FunctionCallError::RespondToModel(
                    "case_mode is required for keyword and regex modes".to_string(),
                )
            })?;
            (
                match args.mode {
                    SearchFileModeArg::Keyword => FileSearchMode::Keyword,
                    SearchFileModeArg::Regex => FileSearchMode::Regex,
                    SearchFileModeArg::List => unreachable!(),
                },
                Some(query),
                Some(match case_mode {
                    SearchFileCaseModeArg::Sensitive => FileSearchCaseMode::Sensitive,
                    SearchFileCaseModeArg::Insensitive => FileSearchCaseMode::Insensitive,
                }),
                DEFAULT_SEARCH_RESULTS,
            )
        }
        SearchFileModeArg::List => {
            if args.query.is_some() || args.case_mode.is_some() {
                return Err(FunctionCallError::RespondToModel(
                    "query and case_mode are not valid for list mode".to_string(),
                ));
            }
            (FileSearchMode::List, None, None, DEFAULT_LIST_RESULTS)
        }
    };
    let max_results = args.max_results.unwrap_or(default_max_results);
    if !(1..=MAX_FILE_SEARCH_RESULTS).contains(&max_results) {
        return Err(FunctionCallError::RespondToModel(format!(
            "max_results must be between 1 and {MAX_FILE_SEARCH_RESULTS}"
        )));
    }
    Ok(FileSearchOptions {
        mode,
        query,
        case_mode,
        recursive: args.recursive,
        include: args.include.clone(),
        exclude: args.exclude.clone(),
        include_ignored: args.include_ignored,
        max_results,
    })
}

impl CoreToolRuntime for SearchFileHandler {}

#[cfg(test)]
#[path = "search_file_tests.rs"]
mod tests;
