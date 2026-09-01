#![allow(clippy::expect_used)]

use anyhow::Result;
use anyhow::bail;
use codex_exec_server::CreateDirectoryOptions;
use codex_exec_server::EnvironmentInfo;
use codex_exec_server::InitializeResponse;
use codex_exec_server::REMOTE_ENVIRONMENT_ID;
use codex_features::Feature;
use codex_protocol::protocol::EnvironmentConfigState;
use codex_protocol::protocol::TurnEnvironmentSelection;
use core_test_support::responses;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_custom_tool_call;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::skip_if_no_remote_env;
use core_test_support::test_codex::local;
use core_test_support::test_codex::test_codex;
use futures::SinkExt;
use futures::StreamExt;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

async fn start_search_unsupported_exec_server() -> Result<(String, JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let websocket_url = format!("ws://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut websocket = accept_async(stream).await?;
        let Some(message) = websocket.next().await.transpose()? else {
            bail!("exec-server client disconnected before initialize");
        };
        let Message::Text(text) = message else {
            bail!("expected initialize request, got {message:?}");
        };
        let initialize: Value = serde_json::from_str(&text)?;
        if initialize["method"] != "initialize" {
            bail!("expected initialize request, got {initialize}");
        }

        let mut environment_info = EnvironmentInfo::local();
        environment_info.capabilities = Default::default();
        let result = serde_json::to_value(InitializeResponse {
            session_id: "search-file-legacy-executor".to_string(),
            environment_info: Some(environment_info.clone()),
        })?;
        websocket
            .send(Message::Text(
                json!({
                    "jsonrpc": "2.0",
                    "id": initialize["id"],
                    "result": result,
                })
                .to_string()
                .into(),
            ))
            .await?;

        while let Some(message) = websocket.next().await.transpose()? {
            match message {
                Message::Text(text) => {
                    let message: Value = serde_json::from_str(&text)?;
                    let Some(id) = message.get("id") else {
                        continue;
                    };
                    let result = match message["method"].as_str() {
                        Some("environment/info") => serde_json::to_value(&environment_info)?,
                        Some("environment/status") => json!({ "status": "ready" }),
                        method => bail!("unexpected exec-server request: {method:?}"),
                    };
                    websocket
                        .send(Message::Text(
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": result,
                            })
                            .to_string()
                            .into(),
                        ))
                        .await?;
                }
                Message::Ping(payload) => websocket.send(Message::Pong(payload)).await?,
                Message::Close(_) => break,
                Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
        Ok(())
    });
    Ok((websocket_url, server))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_file_tool_returns_grouped_matches_to_the_model() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let mut builder = test_codex().with_config(|config| {
        config
            .features
            .enable(Feature::SearchFile)
            .expect("enable search_file feature");
    });
    let test = builder.build_with_auto_env(&server).await?;
    let fixture_dir = test.workspace_path_uri("search-fixtures")?;
    test.fs()
        .create_directory(
            &fixture_dir,
            CreateDirectoryOptions {
                recursive: true,
                follow_symlinks: true,
            },
            /*sandbox*/ None,
        )
        .await?;
    for (name, contents) in [
        ("first.txt", b"before\nneedle one\n".as_slice()),
        ("second.txt", b"needle two\nafter\n".as_slice()),
    ] {
        test.fs()
            .write_file(
                &fixture_dir.join(name)?,
                contents.to_vec(),
                Default::default(),
                /*sandbox*/ None,
            )
            .await?;
    }

    let call_id = "search-file-call";
    let arguments = json!({
        "mode": "keyword",
        "path": "search-fixtures",
        "query": "needle",
        "case_mode": "sensitive"
    });
    let first_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-1"),
            ev_function_call(call_id, "search_file", &arguments.to_string()),
            ev_completed("resp-1"),
        ]),
    )
    .await;
    let final_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-2"),
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-2"),
        ]),
    )
    .await;

    test.submit_text_turn("search the fixture files").await?;

    let first_request = first_mock.single_request();
    assert!(
        first_request.body_json()["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|tool| tool.get("name").and_then(Value::as_str) == Some("search_file"))
    );
    let final_request = final_mock.single_request();
    let (output, success) = final_request
        .function_call_output_content_and_success(call_id)
        .expect("search_file output");
    assert_eq!(success, None);
    let output = output.expect("text output");
    assert!(output.contains("first.txt\n    2: needle one"));
    assert!(output.contains("second.txt\n    1: needle two"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_file_is_available_through_code_mode() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let mut builder = test_codex()
        .with_model("test-gpt-5.1-codex")
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .with_config(|config| {
            config
                .features
                .enable(Feature::CodeMode)
                .expect("enable code mode feature");
            config
                .features
                .enable(Feature::SearchFile)
                .expect("enable search_file feature");
        });
    let test = builder.build_with_auto_env(&server).await?;
    let fixture_dir = test.workspace_path_uri("code-mode-search-fixtures")?;
    test.fs()
        .create_directory(
            &fixture_dir,
            CreateDirectoryOptions {
                recursive: true,
                follow_symlinks: true,
            },
            /*sandbox*/ None,
        )
        .await?;
    test.fs()
        .write_file(
            &fixture_dir.join("nested.txt")?,
            b"code mode needle\n".to_vec(),
            Default::default(),
            /*sandbox*/ None,
        )
        .await?;

    let call_id = "search-file-code-mode";
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-code-mode-1"),
            ev_custom_tool_call(
                call_id,
                "exec",
                r#"
const result = await tools.search_file({
  mode: "keyword",
  path: "code-mode-search-fixtures",
  query: "needle",
  case_mode: "sensitive",
});
text(result);
"#,
            ),
            ev_completed("resp-code-mode-1"),
        ]),
    )
    .await;
    let final_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-code-mode-2"),
            ev_assistant_message("msg-code-mode", "done"),
            ev_completed("resp-code-mode-2"),
        ]),
    )
    .await;

    test.submit_text_turn("search through code mode").await?;

    let request = final_mock.single_request();
    let (output, success) = request
        .custom_tool_call_output_content_and_success(call_id)
        .expect("code mode output");
    assert_ne!(success, Some(false));
    assert!(
        output
            .as_deref()
            .is_some_and(|output| output.contains("1: code mode needle")),
        "code mode output should contain the nested search result: {output:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_file_routes_to_an_explicit_remote_environment() -> Result<()> {
    skip_if_no_network!(Ok(()));
    skip_if_no_remote_env!(Ok(()));

    let server = start_mock_server().await;
    let mut builder = test_codex().with_config(|config| {
        config
            .features
            .enable(Feature::SearchFile)
            .expect("enable search_file feature");
    });
    let test = builder.build_with_remote_and_local_env(&server).await?;
    let remote_selection = test.executor_environment().selection().clone();
    let fixture_dir = remote_selection.cwd.join("selected-search-fixtures")?;
    test.fs()
        .create_directory(
            &fixture_dir,
            CreateDirectoryOptions {
                recursive: true,
                follow_symlinks: true,
            },
            /*sandbox*/ None,
        )
        .await?;
    test.fs()
        .write_file(
            &fixture_dir.join("remote.txt")?,
            b"selected remote needle\n".to_vec(),
            Default::default(),
            /*sandbox*/ None,
        )
        .await?;

    let call_id = "search-file-explicit-remote";
    let response_mock = responses::mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-remote-1"),
                ev_function_call(
                    call_id,
                    "search_file",
                    &json!({
                        "mode": "keyword",
                        "path": "selected-search-fixtures",
                        "query": "needle",
                        "case_mode": "sensitive",
                        "environment_id": REMOTE_ENVIRONMENT_ID,
                    })
                    .to_string(),
                ),
                ev_completed("resp-remote-1"),
            ]),
            sse(vec![
                ev_response_created("resp-remote-2"),
                ev_assistant_message("msg-remote", "done"),
                ev_completed("resp-remote-2"),
            ]),
        ],
    )
    .await;

    test.submit_turn_with_environments(
        "search the selected remote environment",
        Some(vec![local(test.config.cwd.clone()), remote_selection]),
    )
    .await?;

    let request = response_mock
        .last_request()
        .expect("model should receive remote search output");
    let (output, _) = request
        .function_call_output_content_and_success(call_id)
        .expect("search_file output");
    assert!(
        output.is_some_and(|output| output.contains("1: selected remote needle")),
        "selected remote search result should be model visible"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_file_reports_an_explicit_unsupported_environment() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let (exec_server_url, exec_server) = start_search_unsupported_exec_server().await?;
    let server = start_mock_server().await;
    let mut builder = test_codex()
        .with_exec_server_url(exec_server_url)
        .with_config(|config| {
            config
                .features
                .enable(Feature::SearchFile)
                .expect("enable search_file feature");
        });
    let test = builder.build_with_remote_and_local_env(&server).await?;
    let call_id = "search-file-unsupported-remote";
    let response_mock = responses::mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-unsupported-1"),
                ev_function_call(
                    call_id,
                    "search_file",
                    &json!({
                        "mode": "list",
                        "path": ".",
                        "environment_id": REMOTE_ENVIRONMENT_ID,
                    })
                    .to_string(),
                ),
                ev_completed("resp-unsupported-1"),
            ]),
            sse(vec![
                ev_response_created("resp-unsupported-2"),
                ev_assistant_message("msg-unsupported", "done"),
                ev_completed("resp-unsupported-2"),
            ]),
        ],
    )
    .await;
    let remote_selection = TurnEnvironmentSelection {
        environment_id: REMOTE_ENVIRONMENT_ID.to_string(),
        cwd: test.executor_environment().selection().cwd.clone(),
        workspace_roots: test
            .executor_environment()
            .selection()
            .workspace_roots
            .clone(),
        config: EnvironmentConfigState::FromThread,
    };

    test.submit_turn_with_environments(
        "search the unsupported remote environment",
        Some(vec![local(test.config.cwd.clone()), remote_selection]),
    )
    .await?;

    let request = response_mock
        .last_request()
        .expect("model should receive unsupported-environment error");
    let (output, success) = request
        .function_call_output_content_and_success(call_id)
        .expect("search_file output");
    assert_ne!(success, Some(true));
    assert!(output.is_some_and(|output| {
        output.contains("search_file is not supported by environment `remote`")
    }));
    exec_server.abort();
    let _ = exec_server.await;
    Ok(())
}
