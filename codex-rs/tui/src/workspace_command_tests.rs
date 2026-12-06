use super::*;
use codex_app_server_protocol::JSONRPCMessage;
use futures::SinkExt;
use futures::StreamExt;
use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn uncapped_workspace_command_retries_only_the_legacy_windows_cap_rejection()
-> color_eyre::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = crate::resolve_remote_addr(&format!("ws://{}", listener.local_addr()?))?;
    let rejection = json!({"error": {
        "code": JSONRPC_INVALID_REQUEST,
        "message": "custom outputBytesCap is not supported with windows sandbox"
    }});
    let responses = [
        (true, rejection.clone()),
        (
            false,
            json!({"result": {"exitCode": 1, "stdout": "diff", "stderr": ""}}),
        ),
        (true, rejection),
        (
            false,
            json!({"result": {"exitCode": 0, "stdout": "x".repeat(DEFAULT_OUTPUT_BYTES_CAP), "stderr": ""}}),
        ),
        (
            true,
            json!({"error": {"code": JSONRPC_INVALID_REQUEST, "message": "unrelated error"}}),
        ),
    ];
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let mut responses = responses.into_iter();
        let mut uncapped_request = None;
        while let Some(Ok(Message::Text(wire))) = socket.next().await {
            let JSONRPCMessage::Request(request) = serde_json::from_str(&wire)? else {
                continue;
            };
            let mut reply = match request.method.as_str() {
                "initialize" => json!({"result": {"userAgent": "workspace-test/1"}}),
                "command/exec" => {
                    let params: CommandExecParams =
                        serde_json::from_value(request.params.expect("command parameters"))?;
                    let (uncapped, reply) = responses.next().expect("unexpected command request");
                    assert_eq!(params.disable_output_cap, uncapped);
                    assert_eq!(params.sandbox_policy, None);
                    assert_eq!(params.permission_profile, None);
                    if uncapped {
                        uncapped_request = Some((request.id.clone(), params));
                    } else {
                        let (first_id, mut first_params) = uncapped_request.take().unwrap();
                        assert_ne!(request.id, first_id);
                        first_params.disable_output_cap = false;
                        assert_eq!(params, first_params);
                    }
                    reply
                }
                method => panic!("unexpected RPC: {method}"),
            };
            reply["id"] = json!(request.id);
            socket.send(Message::Text(reply.to_string().into())).await?;
        }
        assert!(responses.next().is_none());
        Ok::<_, color_eyre::Report>(())
    });
    let client = crate::connect_remote_app_server(endpoint).await?;
    let runner = AppServerWorkspaceCommandRunner::new(client.request_handle());
    let command = WorkspaceCommand::new(["git", "diff"], std::env::current_dir()?)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .timeout(Duration::from_secs(30))
        .disable_output_cap();

    assert_eq!(
        runner.run(command.clone()).await?,
        WorkspaceCommandOutput {
            exit_code: 1,
            stdout: "diff".into(),
            stderr: String::new(),
        }
    );
    let err = runner.run(command.clone()).await.unwrap_err();
    assert!(err.to_string().contains("Windows sandbox capture limit"));
    let err = runner.run(command).await.unwrap_err();
    assert!(err.to_string().contains("unrelated error"));
    drop(runner);
    client.shutdown().await?;
    server.await??;
    Ok(())
}
