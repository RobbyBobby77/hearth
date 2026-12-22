//! Claude, through Anthropic and through OpenCode.

use super::*;
use crate::{AssistantError, Block, Content, ModelOption, RunOutcome, StopKind, StreamPiece, Wire, run_turn, system_prompt};

pub(super) const MODEL: &str = "claude-opus-5-6";

fn event(kind: &str, rest: Value) -> Value {
    let mut event = json!({ "type": kind });
    event.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
    event
}

fn start() -> Value {
    event(
        "message_start",
        json!({ "message": { "content": [], "stop_reason": null, "usage": {
            "input_tokens": 11, "output_tokens": 1, "cache_read_input_tokens": 9, "cache_creation_input_tokens": 2
        } } }),
    )
}

fn block(index: usize, start: Value, deltas: &[Value]) -> Vec<Value> {
    let mut events = vec![event("content_block_start", json!({ "index": index, "content_block": start }))];
    events.extend(deltas.iter().map(|delta| event("content_block_delta", json!({ "index": index, "delta": delta }))));
    events.push(event("content_block_stop", json!({ "index": index })));
    events
}

fn text_block(index: usize, text: &str) -> Vec<Value> {
    block(index, json!({ "type": "text", "text": "" }), &[json!({ "type": "text_delta", "text": text })])
}

fn thinking_block(index: usize, signature: &str) -> Vec<Value> {
    block(
        index,
        json!({ "type": "thinking", "thinking": "", "signature": "" }),
        &[json!({ "type": "thinking_delta", "thinking": "Looking." }), json!({ "type": "signature_delta", "signature": signature })],
    )
}

fn answer(blocks: Vec<Vec<Value>>, stop: &str) -> Vec<Value> {
    let mut events = vec![start(), event("ping", json!({}))];
    events.extend(blocks.into_iter().flatten());
    events.push(event("message_delta", json!({ "delta": { "stop_reason": stop }, "usage": { "output_tokens": 3 } })));
    events.push(event("message_stop", json!({})));
    events
}

pub(super) fn text(text: &str, stop: &str) -> ResponseTemplate {
    sse(&answer(vec![text_block(0, text)], stop))
}

/// Thinking, then these calls: id, name, input as JSON text.
pub(super) fn calls(calls: &[(&str, &str, &str)]) -> ResponseTemplate {
    let mut blocks = vec![thinking_block(0, "sig-keep")];
    for (offset, (id, name, input)) in calls.iter().enumerate() {
        blocks.push(block(
            offset + 1,
            json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
            &[json!({ "type": "input_json_delta", "partial_json": input })],
        ));
    }
    sse(&answer(blocks, "tool_use"))
}

async fn ask(client: &Client) -> Result<crate::Completion, AssistantError> {
    use crate::Provider;
    client.stream_turn(MODEL, "s", &question(), &mut |_| {}).await
}

#[tokio::test]
async fn sends_the_documented_headers_and_streams_text() {
    let fake = Fake::start(|_, _| text("SkyUI needs the script extender.", "end_turn")).await;
    let mut seen = String::new();
    let mut messages = question();
    let outcome = run_turn(
        &fake.client(Preset::Anthropic),
        MODEL,
        &system_prompt(Some("Skyrim Special Edition")),
        &mut messages,
        &mut 0,
        &host_ok(Arc::default()),
        &mut |piece| {
            if let StreamPiece::Text(text) = piece {
                seen.push_str(&text);
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Finished { stop: StopKind::EndTurn, notice: None }));
    assert_eq!(seen, "SkyUI needs the script extender.");
    let request = fake.first_request().await;
    assert_eq!(request.url.path(), "/messages");
    assert_eq!(request.headers["x-api-key"], KEY);
    assert!(!request.headers.contains_key("authorization"));
    assert_eq!(request.headers["anthropic-version"], "2026-10-21");
    assert_eq!(request.headers["anthropic-beta"], "server-side-fallback-2026-07-01");
    assert!(request.headers["user-agent"].to_str().unwrap().starts_with("Hearth/"));
    assert!(!fake.body(0).to_string().contains(KEY));
}

#[tokio::test]
async fn thinking_goes_back_unchanged_with_every_result() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("toolu_a", "list_mods", "{}"), ("toolu_b", "list_health", "")]),
        _ => text("Nothing is enabled.", "end_turn"),
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut question(), &mut 0, &host_ok(ran.clone()), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    let messages = &fake.body(1)["messages"];
    assert_eq!(messages[1]["content"][0], json!({ "type": "thinking", "thinking": "Looking.", "signature": "sig-keep" }));
    let results = messages[2]["content"].as_array().unwrap();
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["type"], "tool_result");
    assert_eq!(results[0]["is_error"], false);
    assert_eq!(results[1]["tool_use_id"], "toolu_b");
}

#[tokio::test]
async fn an_answer_without_its_ending_is_not_accepted() {
    let fake = Fake::start(|_, _| {
        let mut events = answer(vec![text_block(0, "Partial")], "end_turn");
        events.pop();
        sse(&events)
    })
    .await;
    assert_eq!(ask(&fake.client(Preset::Anthropic)).await.unwrap_err(), AssistantError::Incomplete);
}

#[tokio::test]
async fn when_another_model_takes_over_only_its_own_notes_stay() {
    let fake = Fake::start(|n, _| match n {
        0 => sse(&answer(
            vec![
                thinking_block(0, "first-model"),
                text_block(1, "Let me look."),
                block(2, json!({ "type": "fallback", "from": { "model": "a" }, "to": { "model": "b" } }), &[]),
                thinking_block(3, "second-model"),
                text_block(4, "It's the menu mod."),
            ],
            "end_turn",
        )),
        _ => text("Yes.", "end_turn"),
    })
    .await;
    let client = fake.client(Preset::Anthropic);
    let mut messages = question();
    let host = host_ok(Arc::default());
    run_turn(&client, MODEL, "s", &mut messages, &mut 0, &host, &mut |_| {}).await.unwrap();
    // The saved chat goes through JSON between questions.
    let mut messages: Vec<Message> = serde_json::from_value(serde_json::to_value(&messages).unwrap()).unwrap();
    messages.push(Message::user("Sure?"));
    run_turn(&client, MODEL, "s", &mut messages, &mut 0, &host, &mut |_| {}).await.unwrap();
    let sent = fake.body(1)["messages"][1]["content"].clone();
    let kinds: Vec<_> = sent.as_array().unwrap().iter().map(|block| block["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["text", "fallback", "thinking", "text"]);
    assert_eq!(sent[1]["to"]["model"], "b");
    assert!(!sent.to_string().contains("first-model"));
}

#[tokio::test]
async fn empty_text_is_never_sent_back() {
    let fake = Fake::start(|_, _| sse(&answer(vec![text_block(0, ""), text_block(1, "Here.")], "end_turn"))).await;
    let done = ask(&fake.client(Preset::Anthropic)).await.unwrap();
    assert_eq!(done.content.len(), 1);
    assert_eq!(done.usage.cache_read_input_tokens, 9);
    assert_eq!(done.usage.output_tokens, 3);
}

#[tokio::test]
async fn opencode_gets_claude_requests_in_its_own_way() {
    let fake = Fake::start(|_, _| text("Hi.", "end_turn")).await;
    let client = fake.client(Preset::OpenCode).with_wire(Wire::Messages).with_session("ses_fixture");
    ask(&client).await.unwrap();
    let request = fake.first_request().await;
    assert_eq!(request.url.path(), "/anthropic/v1/messages");
    assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
    assert_eq!(request.headers["x-opencode-session"], "ses_fixture");
    for header in ["x-api-key", "anthropic-beta"] {
        assert!(!request.headers.contains_key(header), "{header}");
    }
    assert!(fake.body(0).get("fallbacks").is_none());
}

#[tokio::test]
async fn busy_moments_are_retried_but_only_before_any_words() {
    let fake = Fake::start(|n, _| match n {
        0 => ResponseTemplate::new(529),
        1 => ResponseTemplate::new(429).insert_header("retry-after", "0"),
        _ => text("back", "end_turn"),
    })
    .await;
    ask(&fake.client(Preset::Anthropic)).await.unwrap();
    assert_eq!(fake.requests(), 3);

    let fake = Fake::start(|_, _| ResponseTemplate::new(500).set_body_string("raw trouble")).await;
    assert_eq!(ask(&fake.client(Preset::Anthropic)).await.unwrap_err(), AssistantError::Overloaded);
    assert_eq!(fake.requests(), 3);

    let fake = Fake::start(|_, _| {
        let mut events = vec![start()];
        events.extend(text_block(0, "Half an ans"));
        events.push(json!({ "type": "error", "error": { "type": "overloaded_error", "message": "raw" } }));
        sse(&events)
    })
    .await;
    assert_eq!(ask(&fake.client(Preset::Anthropic)).await.unwrap_err(), AssistantError::Overloaded);
    assert_eq!(fake.requests(), 1);
}

#[tokio::test]
async fn a_spending_limit_is_not_retried() {
    for limit in [
        ResponseTemplate::new(429),
        ResponseTemplate::new(429).insert_header("retry-after", "0").insert_header("x-should-retry", "false"),
        ResponseTemplate::new(429).insert_header("retry-after", "3600"),
    ] {
        let fake = Fake::start(move |_, _| limit.clone()).await;
        assert!(matches!(ask(&fake.client(Preset::Anthropic)).await, Err(AssistantError::RateLimited { .. })));
        assert_eq!(fake.requests(), 1);
    }
}

#[tokio::test]
async fn an_unreachable_provider_is_a_connection_problem() {
    let client = Client::new(Preset::Anthropic, Some("http://127.0.0.1:1"), Some(KEY)).unwrap().without_waits();
    assert_eq!(ask(&client).await.unwrap_err(), AssistantError::Network);
}

#[tokio::test]
async fn an_answer_cut_off_mid_call_leaves_nothing_broken_behind() {
    let fake = Fake::start(|_, _| {
        let call = block(1, json!({ "type": "tool_use", "id": "toolu_cut", "name": "mod_details", "input": {} }), &[
            json!({ "type": "input_json_delta", "partial_json": "{" }),
        ]);
        sse(&answer(vec![thinking_block(0, "sig"), call], "max_tokens"))
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    let mut messages = question();
    let outcome = run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut messages, &mut 0, &host_ok(ran.clone()), &mut |_| {})
        .await
        .unwrap();
    assert!(matches!(outcome, RunOutcome::Finished { stop: StopKind::MaxTokens, .. }));
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    // Neither the cut-off call nor thinking with nothing after it is kept.
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn lists_models_with_the_same_headers() {
    let fake = Fake::start(|_, _| ResponseTemplate::new(500)).await;
    Mock::given(method("GET"))
        .and(wiremock::matchers::path("/models"))
        .and(wiremock::matchers::query_param("limit", "1000"))
        .and(wiremock::matchers::header("x-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [
            { "id": "claude-sonnet-5-6", "display_name": "Claude Sonnet 5.6", "lifecycle": "active" },
            { "id": "claude-opus-5-6", "display_name": "Claude Opus 5.6", "lifecycle": "active" },
        ] })))
        .expect(1)
        .mount(&fake.server)
        .await;
    let models: Vec<ModelOption> = fake.client(Preset::Anthropic).models().await.unwrap();
    assert_eq!(models[0].id, "claude-opus-5-6");
    assert!(models[0].recommended);
}

#[test]
fn saved_blocks_come_back_exactly() {
    let saved = json!([{ "role": "assistant", "content": [
        { "type": "thinking", "thinking": "Hm.", "signature": "s" },
        { "type": "redacted_thinking", "data": "opaque" },
        { "type": "text", "text": "Hi", "citations": null },
        { "type": "tool_use", "id": "a", "name": "list_mods", "input": {} },
    ] }, { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "a", "content": "{}", "is_error": false }] }]);
    let messages: Vec<Message> = serde_json::from_value(saved.clone()).unwrap();
    let Content::Blocks(blocks) = &messages[0].content else { panic!("blocks") };
    assert!(matches!(blocks[1], Block::Opaque(_)));
    assert_eq!(serde_json::to_value(&messages).unwrap(), saved);
}
