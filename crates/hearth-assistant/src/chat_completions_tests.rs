use crate::{
    AssistantError, ChatClient, Message, Preset, Provider, RunOutcome, StopReason, StreamPiece,
    ToolFuture, run_turn,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use wiremock::matchers::{body_partial_json, header, header_exists, method, path, query_param};
use wiremock::{Mock, MockBuilder, MockServer, Request, ResponseTemplate};

const PRESETS: [Preset; 6] = [
    Preset::OpenAi,
    Preset::OpenRouter,
    Preset::Gemini,
    Preset::Ollama,
    Preset::LmStudio,
    Preset::Custom,
];
const KEY: &str = "fixture-key-for-wiremock";

fn client(preset: Preset, server: &MockServer) -> ChatClient {
    ChatClient::new(preset, &format!("{}/v1/", server.uri()), Some(KEY)).unwrap()
}

fn choice(delta: Value, stop: Option<&str>) -> Value {
    json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": stop }] })
}

fn tool_call(index: u64, id: &str, name: &str, args: &str) -> Value {
    json!({
        "index": index, "type": "function", "id": id,
        "function": { "name": name, "arguments": args }
    })
}

fn sse(frames: &[Value]) -> ResponseTemplate {
    let events: String = frames
        .iter()
        .map(|frame| format!("data: {frame}\n\n"))
        .collect();
    ResponseTemplate::new(200)
        .set_body_raw(format!("{events}data: [DONE]\n\n"), "text/event-stream")
}

fn post() -> MockBuilder {
    Mock::given(method("POST")).and(path("/v1/chat/completions"))
}

fn message_count(count: usize) -> impl Fn(&Request) -> bool {
    move |request| {
        request.body_json::<Value>().is_ok_and(|body| {
            body["messages"]
                .as_array()
                .is_some_and(|messages| messages.len() == count)
        })
    }
}

#[tokio::test]
async fn streams_text_and_usage_for_each_compatible_preset() {
    for preset in PRESETS {
        let server = MockServer::start().await;
        let mock = post().and(body_partial_json(json!({
            "model": "fixture-model", "stream": true,
            "messages": [{ "role": "system", "content": "system" }, { "role": "user", "content": "question" }]
        })));
        let mock = if preset.local() {
            mock
        } else {
            mock.and(header("authorization", format!("Bearer {KEY}")))
        };
        let mock = if preset == Preset::OpenRouter {
            mock.and(header_exists("http-referer"))
                .and(header("x-title", "Hearth Mod Manager"))
        } else {
            mock
        };
        mock.respond_with(sse(&[
            choice(json!({ "content": "Hello" }), None),
            choice(json!({ "content": " there" }), Some("stop")),
            json!({ "choices": [], "usage": { "prompt_tokens": 7, "completion_tokens": 2 } }),
        ]))
        .expect(1)
        .mount(&server)
        .await;
        let mut output = String::new();
        let result = client(preset, &server)
            .stream_turn(
                "fixture-model",
                "system",
                &[Message::user("question")],
                &mut |event| {
                    if let StreamPiece::Text(text) = event {
                        output.push_str(&text);
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(output, "Hello there", "{}", preset.label());
        assert_eq!(result.stop_reason, StopReason::EndTurn);
        assert_eq!(result.usage.input_tokens, 7);
        assert_eq!(result.usage.output_tokens, 2);
        if preset.local() {
            assert!(
                !server.received_requests().await.unwrap()[0]
                    .headers
                    .contains_key("authorization")
            );
        }
    }
}

async fn confirmation_case(preset: Preset) {
    let server = MockServer::start().await;
    post().respond_with(sse(&[
        choice(json!({ "tool_calls": [
            tool_call(1, "change", "set_mod_", r#"{"mod_"#),
            tool_call(0, "read", "list_mods", "{"),
        ] }), None),
        choice(json!({ "tool_calls": [
            { "index": 0, "function": { "arguments": "}" } },
            { "index": 1, "function": { "name": "enabled", "arguments": r#"id":4,"enabled":false}"# } },
        ] }), None),
        choice(json!({}), Some("tool_calls")),
    ])).expect(1).mount(&server).await;
    let reads = AtomicUsize::new(0);
    let host = |name: String, input: Value| -> ToolFuture {
        assert_eq!(name, "list_mods");
        assert_eq!(input, json!({}));
        reads.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { Ok(json!({"mods": []})) })
    };
    let mut history = vec![Message::user("question")];
    let result = run_turn(
        &client(preset, &server),
        "fixture-model",
        "system",
        &mut history,
        &mut 0,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    let RunOutcome::NeedsConfirm { slots } = result else {
        panic!("{} failed to pause for an approval", preset.label());
    };
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].tool_use_id, "read");
    assert!(slots[0].result.is_some());
    assert_eq!(slots[1].tool_use_id, "change");
    assert_eq!(slots[1].name, "set_mod_enabled");
    assert_eq!(slots[1].input, json!({ "mod_id": 4, "enabled": false }));
    assert!(slots[1].result.is_none());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

macro_rules! confirmation_tests {
    ($($test:ident: $preset:ident),+ $(,)?) => {
        $(#[tokio::test]
        async fn $test() {
            confirmation_case(Preset::$preset).await;
        })+
    };
}

confirmation_tests!(
    openai_pauses_for_confirmation: OpenAi,
    openrouter_pauses_for_confirmation: OpenRouter,
    gemini_pauses_for_confirmation: Gemini,
    ollama_pauses_for_confirmation: Ollama,
    lmstudio_pauses_for_confirmation: LmStudio,
    custom_pauses_for_confirmation: Custom,
);

#[tokio::test]
async fn malformed_arguments_return_an_error_and_allow_retry() {
    let server = MockServer::start().await;
    post()
        .and(message_count(2))
        .and(body_partial_json(json!({ "messages": [
        { "role": "system", "content": "s" },
        { "role": "user", "content": "question" }
    ] })))
        .respond_with(sse(&[
            choice(
                json!({ "tool_calls": [tool_call(0, "bad", "list_mods", "{broken")] }),
                None,
            ),
            choice(json!({}), Some("tool_calls")),
        ]))
        .expect(1)
        .mount(&server)
        .await;
    post().and(message_count(4)).and(body_partial_json(json!({ "messages": [
        { "role": "system", "content": "s" },
        { "role": "user", "content": "question" },
        { "role": "assistant", "content": null, "tool_calls": [{
            "id": "bad", "type": "function", "function": { "name": "list_mods", "arguments": "{}" }
        }] },
        { "role": "tool", "tool_call_id": "bad",
          "content": json!({ "is_error": true, "error": "That tool input was incomplete." }).to_string()
        }
    ] }))).respond_with(sse(&[
        choice(json!({ "tool_calls": [tool_call(0, "retry", "list_mods", "{}")] }), None),
        choice(json!({}), Some("tool_calls")),
    ])).expect(1).mount(&server).await;
    post()
        .respond_with(sse(&[choice(json!({ "content": "Done." }), Some("stop"))]))
        .with_priority(10)
        .expect(1)
        .mount(&server)
        .await;
    let reads = AtomicUsize::new(0);
    let host = |_: String, _: Value| -> ToolFuture {
        reads.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { Ok(json!({})) })
    };
    let result = run_turn(
        &client(Preset::OpenAi, &server),
        "fixture-model",
        "s",
        &mut vec![Message::user("question")],
        &mut 0,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(result, RunOutcome::Finished { .. }));
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn returns_safe_errors_for_every_compatible_preset() {
    let server = MockServer::start().await;
    let cases = [
        (401, AssistantError::Unauthorized),
        (
            429,
            AssistantError::RateLimited {
                retry_after_secs: 2,
            },
        ),
        (503, AssistantError::Overloaded),
        (400, AssistantError::ToolsUnsupported),
    ];
    for (status, expected) in cases {
        let model = status.to_string();
        post().and(body_partial_json(json!({ "model": model })))
            .respond_with(ResponseTemplate::new(status).insert_header("retry-after", "2")
                .set_body_json(json!({ "error": { "message": "This model does not support tools. private body" } })))
            .expect(PRESETS.len() as u64).mount(&server).await;
        for preset in PRESETS {
            let error = client(preset, &server)
                .stream_turn(&model, "s", &[], &mut |_| {})
                .await
                .unwrap_err();
            assert_eq!(error, expected);
            assert!(!preset.message(&error).contains("private body"));
        }
    }
}

#[tokio::test]
async fn gemini_replays_signatures_from_calls_without_an_index() {
    let server = MockServer::start().await;
    let call = json!({
        "type": "function", "id": "signed-id",
        "function": { "name": "list_mods", "arguments": "{}" },
        "extra_content": { "google": { "thought_signature": "signed" } }
    });
    post()
        .and(message_count(2))
        .and(body_partial_json(json!({ "messages": [
        { "role": "system", "content": "s" }, { "role": "user", "content": "question" }
    ] })))
        .respond_with(sse(&[
            choice(json!({ "tool_calls": [call] }), None),
            choice(json!({}), Some("stop")),
        ]))
        .expect(1)
        .mount(&server)
        .await;
    post()
        .and(body_partial_json(json!({ "messages": [
        { "role": "system", "content": "s" }, { "role": "user", "content": "question" },
        { "role": "assistant", "content": null, "tool_calls": [call] },
        { "role": "tool", "tool_call_id": "signed-id", "content": "{}" }
    ] })))
        .respond_with(sse(&[choice(json!({ "content": "Done." }), Some("stop"))]))
        .expect(1)
        .mount(&server)
        .await;
    let host = |_: String, _: Value| -> ToolFuture { Box::pin(async { Ok(json!({})) }) };
    run_turn(
        &client(Preset::Gemini, &server),
        "fixture-model",
        "s",
        &mut vec![Message::user("question")],
        &mut 0,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn discovers_models_and_filters_openrouter_for_tools() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(query_param("supported_parameters", "tools"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "model" }] })),
        )
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        client(Preset::OpenRouter, &server).models().await.unwrap(),
        ["model"]
    );
}

#[test]
fn custom_url_rejects_embedded_secrets_and_insecure_remote_destinations() {
    for url in [
        "https://user:password@example.com/v1",
        "https://example.com/v1?key=secret",
        "https://example.com/v1#secret",
        "http://example.com/v1",
    ] {
        assert!(crate::compatible_base(url).is_err());
    }
    assert!(crate::compatible_base("https://example.com/v1").is_ok());
    assert!(crate::compatible_base("http://[::1]:1234/v1").is_ok());
}
