use super::*;
use pretty_assertions::assert_eq;

fn args(mode: SearchFileModeArg) -> SearchFileArgs {
    SearchFileArgs {
        mode,
        path: ".".to_string(),
        query: None,
        case_mode: None,
        recursive: true,
        include: Vec::new(),
        exclude: Vec::new(),
        include_ignored: false,
        max_results: None,
        environment_id: None,
    }
}

#[test]
fn validates_keyword_options_and_defaults() {
    let mut args = args(SearchFileModeArg::Keyword);
    args.query = Some("needle".to_string());
    args.case_mode = Some(SearchFileCaseModeArg::Insensitive);

    assert_eq!(
        validated_options(&args).expect("valid options"),
        FileSearchOptions {
            mode: FileSearchMode::Keyword,
            query: Some("needle".to_string()),
            case_mode: Some(FileSearchCaseMode::Insensitive),
            recursive: true,
            include: Vec::new(),
            exclude: Vec::new(),
            include_ignored: false,
            max_results: DEFAULT_SEARCH_RESULTS,
        }
    );
}

#[test]
fn list_rejects_search_only_fields() {
    let mut args = args(SearchFileModeArg::List);
    args.query = Some("unexpected".to_string());

    let error = validated_options(&args).expect_err("list query must fail");
    assert_eq!(
        error.to_string(),
        "query and case_mode are not valid for list mode"
    );
}

#[test]
fn rejects_out_of_range_result_limit() {
    let mut args = args(SearchFileModeArg::List);
    args.max_results = Some(MAX_FILE_SEARCH_RESULTS + 1);

    let error = validated_options(&args).expect_err("oversized limit must fail");
    assert_eq!(
        error.to_string(),
        format!("max_results must be between 1 and {MAX_FILE_SEARCH_RESULTS}")
    );
}
