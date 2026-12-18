use std::path::Path;
use std::process::Output;

use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk_0123456789abcdef0123456789abcdef01234567";

fn cli(dir: &Path, server: &str, args: &[&str]) -> Output {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_elevenlabs"));
    cmd.args(["--base-url", server])
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("APPDATA")
        .env("NO_COLOR", "1")
        .env("FERN_CLI_CREDENTIAL_STORE", "file")
        .env("ELEVENLABS_API_KEY", KEY)
        .env("ELEVENLABS_TELEMETRY", "0");
    for var in ["ELEVENLABS_BASE_URL", "ELEVENLABS_VIA", "ELEVENLABS_OUTPUT"] {
        cmd.env_remove(var);
    }
    cmd.output().expect("failed to spawn the elevenlabs binary")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn write(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, text).unwrap();
}

fn tool_config() -> Value {
    json!({
        "name": "lookup",
        "description": "Lookup tool",
        "type": "webhook",
        "api_schema": {
            "url": "https://api.example.com/webhook",
            "method": "POST",
            "headers": {}
        }
    })
}

fn setup_tools_project(dir: &Path) {
    write(dir, "tool_configs/lookup.json", &tool_config().to_string());
    write(
        dir,
        "tools.json",
        &json!({
            "tools": [
                {
                    "type": "webhook",
                    "config": "tool_configs/lookup.json",
                    "id": "tool_1"
                }
            ]
        })
        .to_string(),
    );
}

#[tokio::test]
async fn tools_push_preserves_existing_response_mocks() {
    let server = MockServer::start().await;
    let mocks = json!([
        {
            "parameter_conditions": [],
            "mock_result": "{\"status\": \"ok\"}",
            "is_error": false
        },
        {
            "parameter_conditions": [
                {
                    "path": "order_id",
                    "eval": { "type": "exact", "expected": "missing" }
                }
            ],
            "mock_result": "not found",
            "is_error": true
        }
    ]);

    let mut server_tool_config = tool_config();
    server_tool_config["description"] = json!("Old server description");

    Mock::given(method("GET"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": server_tool_config,
            "response_mocks": mocks
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": tool_config(),
            "response_mocks": mocks
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    setup_tools_project(dir.path());

    let out = cli(dir.path(), &server.uri(), &["tools", "push"]);
    assert!(out.status.success(), "expected exit 0:\n{}", stdout(&out));

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|r| r.method.as_str() == "PATCH" && r.url.path() == "/v1/convai/tools/tool_1")
        .expect("expected a PATCH request to /v1/convai/tools/tool_1");

    let body: Value = serde_json::from_slice(&patch.body).expect("PATCH body must be JSON");
    assert_eq!(body.get("tool_config"), Some(&tool_config()));
    assert_eq!(
        body.get("response_mocks"),
        Some(&mocks),
        "PATCH body must include existing response_mocks so the API does not clear them"
    );
}

#[tokio::test]
async fn tools_push_omits_response_mocks_when_null_on_server() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": tool_config(),
            "response_mocks": null
        })))
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": tool_config(),
            "response_mocks": null
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    setup_tools_project(dir.path());

    let out = cli(dir.path(), &server.uri(), &["tools", "push"]);
    assert!(out.status.success(), "expected exit 0:\n{}", stdout(&out));

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|r| r.method.as_str() == "PATCH" && r.url.path() == "/v1/convai/tools/tool_1")
        .expect("expected a PATCH request to /v1/convai/tools/tool_1");

    let body: Value = serde_json::from_slice(&patch.body).expect("PATCH body must be JSON");
    assert_eq!(body.get("tool_config"), Some(&tool_config()));
    assert!(
        body.get("response_mocks").is_none(),
        "PATCH body should omit response_mocks when server value is null"
    );
}

#[tokio::test]
async fn tools_push_refuses_patch_when_get_fails() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"detail": "not found"})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": tool_config()
        })))
        .expect(0)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    setup_tools_project(dir.path());

    let out = cli(dir.path(), &server.uri(), &["tools", "push"]);
    assert!(
        !out.status.success(),
        "expected non-zero exit when GET fails:\n{}",
        stdout(&out)
    );
}

#[tokio::test]
async fn tools_push_refuses_patch_when_get_response_is_malformed() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"tool_config": null})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PATCH"))
        .and(path("/v1/convai/tools/tool_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "tool_1",
            "tool_config": tool_config()
        })))
        .expect(0)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    setup_tools_project(dir.path());

    let out = cli(dir.path(), &server.uri(), &["tools", "push"]);
    assert!(
        !out.status.success(),
        "expected non-zero exit when GET response lacks tool_config:\n{}",
        stdout(&out)
    );
}
