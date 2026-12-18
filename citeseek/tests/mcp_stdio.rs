// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Integration test for the headless MCP server.
//!
//! Spawns `citeseek --mcp` as a child process and drives it over stdio with a
//! tiny hand-written JSON-RPC client: `initialize`, `tools/list`, and one
//! read-only `tools/call`. The tool list must be derived from the capability
//! registry, so the tool count must equal the number of capabilities that opt
//! into MCP.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout};

/// Protocol version supported by the server (see `rmcp::model::ProtocolVersion`).
const PROTOCOL_VERSION: &str = "2025-06-18";

/// Number of registry capabilities that advertise themselves as MCP tools.
fn expected_tool_count() -> usize {
    citeseek::capabilities::all()
        .iter()
        .filter(|cap| cap.expose_mcp == Some(true))
        .count()
}

/// Write one newline-delimited JSON-RPC frame to the server's stdin.
async fn send(stdin: &mut ChildStdin, message: Value) {
    let mut line = serde_json::to_string(&message).expect("serialize MCP request");
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.expect("write MCP request");
    stdin.flush().await.expect("flush MCP request");
}

/// Read stdout frames until the response with `id` arrives, skipping
/// notifications (which carry no `id`).
async fn recv(lines: &mut Lines<BufReader<ChildStdout>>, id: i64) -> Value {
    loop {
        let line = tokio::time::timeout(Duration::from_secs(30), lines.next_line())
            .await
            .expect("timed out waiting for an MCP response")
            .expect("failed to read MCP stdout")
            .expect("MCP stdout closed before the response arrived");
        let value: Value = serde_json::from_str(&line).expect("MCP frame is not JSON");
        if value.get("id").and_then(Value::as_i64) == Some(id) {
            return value;
        }
    }
}

#[tokio::test]
async fn mcp_stdio_derives_tools_from_registry_and_calls_read_only_tool() {
    let data_dir = tempfile::tempdir().expect("create temp data dir");

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_citeseek"))
        .arg("--mcp")
        .env("DATA_DIR", data_dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn headless MCP server");

    let mut stdin = child.stdin.take().expect("child stdin");
    let stdout = child.stdout.take().expect("child stdout");
    let mut lines = BufReader::new(stdout).lines();

    // 1. initialize
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "citeseek-mcp-test", "version": "1.0" }
            }
        }),
    )
    .await;
    let init = recv(&mut lines, 1).await;
    assert!(
        init["result"]["protocolVersion"].is_string(),
        "initialize must negotiate a protocol version: {init}"
    );

    // 2. notifications/initialized (no response expected)
    send(
        &mut stdin,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }),
    )
    .await;

    // 3. tools/list must exactly mirror the registry's expose_mcp capabilities.
    send(&mut stdin, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
    let listed = recv(&mut lines, 2).await;
    let tools = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list result missing tools array: {listed}"))
        .clone();

    assert_eq!(
        tools.len(),
        expected_tool_count(),
        "MCP tool count must equal the number of expose_mcp capabilities"
    );
    assert!(
        tools
            .iter()
            .all(|tool| tool["name"].is_string() && tool["inputSchema"].is_object()),
        "every derived tool needs a name and an input JSON Schema"
    );

    // Destructive capabilities must carry the matching MCP annotation.
    let delete = tools
        .iter()
        .find(|tool| tool["name"] == "collections.delete")
        .expect("collections.delete must be exposed as an MCP tool");
    assert_eq!(
        delete["annotations"]["destructiveHint"],
        json!(true),
        "destructive capabilities must set destructiveHint"
    );
    assert_eq!(
        delete["annotations"]["readOnlyHint"],
        json!(false),
        "destructive capabilities are not read-only"
    );

    // 4. call one read-only tool over stdio.
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "embedding.provider.get", "arguments": {} }
        }),
    )
    .await;
    let called = recv(&mut lines, 3).await;
    assert!(
        called["result"].is_object(),
        "tools/call must return a result object: {called}"
    );
    assert_ne!(
        called["result"]["isError"],
        json!(true),
        "read-only embedding.provider.get must not report a tool error: {called}"
    );
    assert!(
        called["result"]["structuredContent"]["provider"].is_string(),
        "structured tool output should carry the provider: {called}"
    );

    let _ = child.kill().await;
}
