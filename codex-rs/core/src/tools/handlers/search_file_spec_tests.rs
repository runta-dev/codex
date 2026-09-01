use super::*;
use pretty_assertions::assert_eq;

#[test]
fn environment_id_is_only_exposed_for_multiple_environments() {
    let ToolSpec::Function(single) = create_search_file_tool(SearchFileToolOptions {
        include_environment_id: false,
    }) else {
        panic!("expected function tool");
    };
    let ToolSpec::Function(multiple) = create_search_file_tool(SearchFileToolOptions {
        include_environment_id: true,
    }) else {
        panic!("expected function tool");
    };

    assert_eq!(single.name, "search_file");
    assert!(
        !single
            .parameters
            .properties
            .expect("properties")
            .contains_key("environment_id")
    );
    assert!(
        multiple
            .parameters
            .properties
            .expect("properties")
            .contains_key("environment_id")
    );
}
