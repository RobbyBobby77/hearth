//! Everyone who copies OpenAI's older format.

use super::*;
use crate::{AssistantError, Block, Provider, RunOutcome, StopKind, StopReason, StreamPiece, run_turn};
use wiremock::matchers::{body_json, header, path, query_param};

const PRESETS: [Preset; 6] =
    [Preset::OpenRouter, Preset::Gemini, Preset::Ollama, Preset::OllamaCloud, Preset::LmStudio, Preset::Custom];

pub(super) fn choice(delta: Value, stop: Option<&str>) -> Value {
    json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": stop }] })
}

fn tool_call(index: u64, id: &str, name: &str, args: &str) -> Value {
    json!({ "index": index, "type": "function", "id": id, "function": { "name": name, "arguments": args } })
}

fn stream(frames: &[Value]) -> ResponseTemplate {
    let mut events: String = frames.iter().map(|frame| format!("data: {frame}\n\n")).collect();
    events.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200).set_body_raw(events, "text/event-stream")
}

async fn ask(client: &Client) -> Result<crate::Completion, AssistantError> {
    client.stream_turn("fixture-model", "s", &question(), &mut |_| {}).await
}

#[tokio::test]
async fn every_copy_of_the_format_streams_text_and_usage() {
    for preset in PRESETS {
        let fake = Fake::start(|_, _| {
            stream(&[
                choice(json!({ "role": "assistant", "content": "" }), None),
                choice(json!({ "content": "Hello" }), None),
                choice(json!({ "content": " there" }), Some("stop")),
                json!({ "choices": [], "usage": { "prompt_tokens": 7, "completion_tokens": 2 } }),
            ])
        })
        .await;
        let mut seen = String::new();
        let done = fake
            .client(preset)
            .stream_turn("fixture-model", "system", &question(), &mut |piece| {
                if let StreamPiece::Text(text) = piece {
                    seen.push_str(&text);
                }
            })
            .await
            .unwrap();
        assert_eq!(seen, "Hello there", "{}", preset.label());
        assert_eq!(done.stop_reason, StopReason::EndTurn);
        assert_eq!((done.usage.input_tokens, done.usage.output_tokens), (7, 2));
        let request = fake.first_request().await;
        assert!(request.url.path().ends_with("/chat/completions"));
        assert_eq!(fake.body(0)["messages"][0], json!({ "role": "system", "content": "system" }));
        // Servers on this PC never see a key, not even one saved for later.
        assert_eq!(request.headers.contains_key("authorization"), !preset.local(), "{}", preset.label());
        assert_eq!(request.headers.contains_key("x-title"), preset == Preset::OpenRouter);
        assert_eq!(fake.body(0).get("provider").is_some(), preset == Preset::OpenRouter);
    }
}

#[tokio::test]
async fn calls_that_arrive_in_pieces_pause_for_an_answer() {
    for preset in PRESETS {
        let fake = Fake::start(|_, _| {
            stream(&[
                choice(json!({ "tool_calls": [
                    tool_call(1, "change", "set_mod_", r#"{"mod_"#),
                    tool_call(0, "read", "list_mods", "{"),
                ] }), None),
                choice(json!({ "tool_calls": [
                    { "index": 0, "function": { "arguments": "}" } },
                    { "index": 1, "function": { "name": "enabled", "arguments": r#"id":4,"enabled":false}"# } },
                ] }), None),
                choice(json!({}), Some("tool_calls")),
            ])
        })
        .await;
        let ran = Arc::new(AtomicUsize::new(0));
        let outcome = run_turn(&fake.client(preset), "m", "s", &mut question(), &mut 0, &host_ok(ran.clone()), &mut |_| {})
            .await
            .unwrap();
        let RunOutcome::NeedsConfirm { slots } = outcome else { panic!("{} didn't wait", preset.label()) };
        assert_eq!(ran.load(Ordering::SeqCst), 1);
        assert_eq!(slots[0].tool_use_id, "read");
        assert!(slots[0].result.is_some() && slots[1].result.is_none());
        assert_eq!((slots[1].name.as_str(), &slots[1].input), ("set_mod_enabled", &json!({ "mod_id": 4, "enabled": false })));
        assert_eq!(fake.requests(), 1);
    }
}

#[tokio::test]
async fn looser_servers_still_work() {
    // The same name in every piece, no index, no id, an object instead of
    // text, a blank input, and a plain stop at the end.
    let fake = Fake::start(|n, _| match n {
        0 => stream(&[
            choice(json!({ "tool_calls": [{ "function": { "name": "list_mods", "arguments": "" } }] }), None),
            choice(json!({}), Some("stop")),
        ]),
        1 => stream(&[
            choice(json!({ "tool_calls": [{ "index": 0, "id": "x", "function": { "name": "mod_details", "arguments": { "mod_id": 3 } } }] }), None),
            choice(json!({ "tool_calls": [{ "index": 0, "id": "x", "function": { "name": "mod_details" } }] }), None),
            choice(json!({}), Some("tool_calls")),
            choice(json!({}), Some("stop")),
        ]),
        _ => stream(&[choice(json!({ "content": "Done." }), Some("stop"))]),
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    let outcome = run_turn(&fake.client(Preset::Ollama), "m", "s", &mut question(), &mut 0, &host_ok(ran.clone()), &mut |_| {})
        .await
        .unwrap();
    assert!(matches!(outcome, RunOutcome::Finished { stop: StopKind::EndTurn, notice: None }));
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    let sent = fake.body(2)["messages"].clone();
    assert_eq!(sent[2]["tool_calls"][0]["id"], sent[3]["tool_call_id"]);
    assert_eq!(sent[4]["tool_calls"][0]["function"], json!({ "name": "mod_details", "arguments": "{\"mod_id\":3}" }));
}

#[tokio::test]
async fn gemini_signatures_go_back_with_their_call() {
    let call = json!({
        "type": "function", "id": "signed-id",
        "function": { "name": "list_mods", "arguments": "{}" },
        "extra_content": { "google": { "thought_signature": "signed" } }
    });
    let first = call.clone();
    let fake = Fake::start(move |n, _| match n {
        0 => stream(&[choice(json!({ "tool_calls": [first] }), None), choice(json!({}), Some("stop"))]),
        _ => stream(&[choice(json!({ "content": "Done." }), Some("stop"))]),
    })
    .await;
    run_turn(&fake.client(Preset::Gemini), "m", "s", &mut question(), &mut 0, &host_ok(Arc::default()), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fake.body(1)["messages"][2], json!({ "role": "assistant", "content": null, "tool_calls": [call] }));
}

#[tokio::test]
async fn thinking_is_shown_and_returned_to_models_that_need_it() {
    // DeepSeek, Kimi and GLM refuse a tool result without the thinking that
    // led to it. Ollama only shows it.
    for (preset, key, goes_back) in [(Preset::OpenCode, "reasoning_content", true), (Preset::Ollama, "reasoning", false)] {
        let fake = Fake::start(move |n, _| match n {
            0 => stream(&[
                choice(json!({ key: "Check " }), None),
                choice(json!({ key: "mods." }), None),
                choice(json!({ "tool_calls": [tool_call(0, "a", "list_mods", "{}")] }), Some("tool_calls")),
            ]),
            _ => stream(&[choice(json!({ "content": "Done." }), Some("stop"))]),
        })
        .await;
        let mut thinking = String::new();
        run_turn(&fake.client(preset), "m", "s", &mut question(), &mut 0, &host_ok(Arc::default()), &mut |piece| {
            if let StreamPiece::Thinking(text) = piece {
                thinking.push_str(&text);
            }
        })
        .await
        .unwrap();
        assert_eq!(thinking, "Check mods.");
        let sent = fake.body(1)["messages"][2].clone();
        assert_eq!(sent.get("reasoning_content").is_some(), goes_back, "{sent}");
        assert!(sent.get("reasoning").is_none());
        assert!(!goes_back || sent["reasoning_content"] == "Check mods.");
    }
}

#[tokio::test]
async fn openrouter_reasoning_details_go_back_whole() {
    let details = json!([{ "type": "reasoning.text", "text": "Hm.", "signature": "s", "index": 0 }]);
    let first = details.clone();
    let fake = Fake::start(move |n, _| match n {
        0 => stream(&[
            choice(json!({ "reasoning": "Hm.", "reasoning_details": first }), None),
            choice(json!({ "tool_calls": [tool_call(0, "a", "list_mods", "{}")] }), Some("tool_calls")),
        ]),
        _ => stream(&[choice(json!({ "content": "Done." }), Some("stop"))]),
    })
    .await;
    run_turn(&fake.client(Preset::OpenRouter), "m", "s", &mut question(), &mut 0, &host_ok(Arc::default()), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fake.body(1)["messages"][2]["reasoning_details"], details);
}

#[tokio::test]
async fn problems_get_the_right_name_for_every_provider() {
    for preset in PRESETS {
        for (status, message, expected) in [
            (401, "raw", AssistantError::Unauthorized),
            (400, "fixture-model does not support tools", AssistantError::ToolsUnsupported),
            (503, "raw", AssistantError::Overloaded),
            (404, "model 'fixture-model' not found", AssistantError::ModelNotFound),
        ] {
            let fake = Fake::start(move |_, _| ResponseTemplate::new(status).set_body_json(json!({ "error": { "message": message } }))).await;
            assert_eq!(ask(&fake.client(preset)).await.unwrap_err(), expected, "{}", preset.label());
        }
    }
    let fake = Fake::start(|_, _| stream(&[json!({ "error": { "code": 502, "message": "raw" } })])).await;
    assert_eq!(ask(&fake.client(Preset::OpenRouter)).await.unwrap_err(), AssistantError::Overloaded);
    let fake = Fake::start(|_, _| stream(&[choice(json!({ "content": "Half" }), None)])).await;
    assert_eq!(ask(&fake.client(Preset::Custom)).await.unwrap_err(), AssistantError::Incomplete);
}

#[tokio::test]
async fn refusals_and_long_answers_are_told_apart() {
    for (finish, stop) in [("content_filter", StopReason::Refusal), ("length", StopReason::MaxTokens)] {
        let fake = Fake::start(move |_, _| stream(&[choice(json!({ "content": "Well" }), Some(finish))])).await;
        let done = ask(&fake.client(Preset::Custom)).await.unwrap();
        assert_eq!(done.stop_reason, stop);
        assert!(matches!(done.content.as_slice(), [Block::Text { text, .. }] if text == "Well"));
    }
}

#[tokio::test]
async fn model_lists_come_from_each_providers_own_address() {
    for (preset, at, body) in [
        (Preset::OpenRouter, "/models", json!({ "data": [{ "id": "a/model", "name": "Model" }] })),
        (Preset::OllamaCloud, "/api/tags", json!({ "models": [{ "name": "a/model" }] })),
        (Preset::LmStudio, "/models", json!({ "data": [{ "id": "a/model" }] })),
        (Preset::OpenCode, "/v1/models", json!({ "data": [{ "id": "a/model" }] })),
    ] {
        let server = MockServer::start().await;
        let mut mock = Mock::given(method("GET")).and(path(at));
        if preset == Preset::OpenRouter {
            mock = mock.and(query_param("supported_parameters", "tools"));
        }
        if !preset.local() {
            mock = mock.and(header("authorization", format!("Bearer {KEY}")));
        }
        mock.respond_with(ResponseTemplate::new(200).set_body_json(body)).expect(1).mount(&server).await;
        let client = Client::new(preset, Some(&server.uri()), Some(KEY)).unwrap();
        assert_eq!(client.models().await.unwrap()[0].id, "a/model", "{}", preset.label());
    }
}

#[tokio::test]
async fn openrouter_keys_are_checked_because_its_list_is_public() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/key")).respond_with(ResponseTemplate::new(401)).expect(1).mount(&server).await;
    let client = |preset| Client::new(preset, Some(&server.uri()), Some(KEY)).unwrap();
    assert_eq!(client(Preset::OpenRouter).check_key().await.unwrap_err(), AssistantError::Unauthorized);
    // Everyone else's list already needs a working key.
    client(Preset::OpenAi).check_key().await.unwrap();
}

#[tokio::test]
async fn ollama_cloud_keys_are_checked_because_its_list_is_public() {
    // What ollama.com answers to a wrong key, and to a good one with nothing to say.
    let wrong = json!({ "error": { "message": "Unauthorized", "type": "api_error", "param": null, "code": null } });
    let empty = json!({ "error": { "message": "[] is too short - 'messages'", "type": "invalid_request_error" } });
    for (status, body, expected) in [(401, wrong, Err(AssistantError::Unauthorized)), (400, empty, Ok(()))] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "models": [{ "name": "glm-5.4" }] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", format!("Bearer {KEY}")))
            // A real model and no messages, so nothing runs and nothing is charged.
            .and(body_json(json!({ "model": "glm-5.4", "messages": [] })))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::new(Preset::OllamaCloud, Some(&server.uri()), Some(KEY)).unwrap();
        assert_eq!(client.check_key().await, expected);
    }
}

#[tokio::test]
async fn a_custom_address_that_isnt_an_ai_server_says_so() {
    for reply in [ResponseTemplate::new(404), ResponseTemplate::new(200).set_body_string("<html>router login</html>")] {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(reply).mount(&server).await;
        let client = Client::new(Preset::Custom, Some(&server.uri()), None).unwrap();
        assert_eq!(client.models().await.unwrap_err(), AssistantError::InvalidEndpoint);
    }
}
