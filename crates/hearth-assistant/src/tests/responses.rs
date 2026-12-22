//! GPT models, through OpenAI and through OpenCode.

use super::*;
use crate::{AssistantError, Block, Provider, RunOutcome, StopKind, StopReason, StreamPiece, Wire, run_turn};

const MODEL: &str = "gpt-6.2-sol";

fn message(id: &str, text: &str) -> Value {
    json!({ "type": "message", "id": id, "role": "assistant", "status": "completed", "phase": "final_answer",
        "content": [{ "type": "output_text", "text": text, "annotations": [] }] })
}

fn reasoning(id: &str) -> Value {
    json!({ "type": "reasoning", "id": id, "summary": [], "encrypted_content": format!("sealed-{id}") })
}

fn call(call_id: &str, name: &str, arguments: &str) -> Value {
    json!({ "type": "function_call", "id": format!("fc_{call_id}"), "call_id": call_id, "name": name,
        "arguments": arguments, "status": "completed" })
}

fn stream(items: &[Value], ending: Value) -> ResponseTemplate {
    let mut events = vec![json!({ "type": "response.created", "response": { "status": "in_progress" } })];
    for (index, item) in items.iter().enumerate() {
        events.push(json!({ "type": "response.output_item.added", "output_index": index, "item": { "type": item["type"] } }));
        if let Some(text) = item["content"][0]["text"].as_str() {
            events.push(json!({ "type": "response.output_text.delta", "output_index": index, "delta": text }));
        }
        events.push(json!({ "type": "response.output_item.done", "output_index": index, "item": item }));
    }
    events.push(ending);
    sse(&events)
}

fn completed() -> Value {
    json!({ "type": "response.completed", "response": { "status": "completed", "output": [],
        "usage": { "input_tokens": 70, "output_tokens": 8, "input_tokens_details": { "cached_tokens": 64 } } } })
}

async fn ask(client: &Client) -> Result<crate::Completion, AssistantError> {
    client.stream_turn(MODEL, "s", &question(), &mut |_| {}).await
}

#[tokio::test]
async fn a_whole_tool_round_replays_every_item_unchanged() {
    let fake = Fake::start(|n, _| match n {
        0 => stream(&[reasoning("rs_1"), message("msg_1", "Let me look."), call("call_1", "list_mods", "{}")], completed()),
        _ => stream(&[message("msg_2", "It's SkyUI.")], completed()),
    })
    .await;
    let mut messages = question();
    let mut seen = String::new();
    let outcome = run_turn(
        &fake.client(Preset::OpenAi),
        MODEL,
        "instructions",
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
    assert_eq!(seen, "Let me look.It's SkyUI.");

    let request = fake.first_request().await;
    assert_eq!(request.url.path(), "/responses");
    assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
    let first = fake.body(0);
    assert_eq!(first["store"], false);
    assert_eq!(first["stream"], true);
    assert_eq!(first["instructions"], "instructions");
    assert_eq!(first["input"], json!([{ "role": "user", "content": "Why does the main menu crash?" }]));
    assert_eq!(first["tools"][0]["type"], "function");
    assert!(first["tools"].as_array().unwrap().iter().all(|tool| tool["strict"] == false && tool["parameters"]["type"] == "object"));

    let input = fake.body(1)["input"].clone();
    assert_eq!(input[1], reasoning("rs_1"));
    assert_eq!(input[2], message("msg_1", "Let me look."));
    assert_eq!(input[3], call("call_1", "list_mods", "{}"));
    assert_eq!(input[4]["type"], "function_call_output");
    assert_eq!(input[4]["call_id"], "call_1");
}

#[tokio::test]
async fn a_chat_from_another_provider_is_written_out_in_plain_items() {
    let fake = Fake::start(|_, _| stream(&[message("msg", "Yes.")], completed())).await;
    let mut messages = question();
    messages.push(Message::assistant(vec![
        Block::Text { text: "Let me look.".into(), extra: Default::default() },
        Block::ToolUse { id: "call_1".into(), name: "list_mods".into(), input: json!({}), extra: Default::default() },
    ]));
    messages.push(crate::tool_result_message(&[crate::tool_result("call_1", Err("No mods.".into()))]));
    messages.push(Message::user("So?"));
    fake.client(Preset::OpenAi).stream_turn(MODEL, "s", &messages, &mut |_| {}).await.unwrap();
    assert_eq!(
        fake.body(0)["input"],
        json!([
            { "role": "user", "content": "Why does the main menu crash?" },
            { "role": "assistant", "content": "Let me look." },
            { "type": "function_call", "call_id": "call_1", "name": "list_mods", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "call_1", "output": "{\"error\":\"No mods.\",\"is_error\":true}" },
            { "role": "user", "content": "So?" },
        ])
    );
}

#[tokio::test]
async fn unusable_reasoning_and_arguments_are_handled() {
    let fake = Fake::start(|_, _| {
        let mut bare = reasoning("rs");
        bare["encrypted_content"] = Value::Null;
        stream(&[bare, call("a", "list_mods", ""), call("b", "mod_details", "{\"mod_id\":")], completed())
    })
    .await;
    let done = ask(&fake.client(Preset::OpenAi)).await.unwrap();
    assert_eq!(done.stop_reason, StopReason::ToolCalls);
    // Reasoning that can't be replayed is left out instead of failing later.
    assert_eq!(done.content.len(), 2);
    assert_eq!(done.invalid_inputs, [1]);
    assert_eq!((done.usage.input_tokens, done.usage.cache_read_input_tokens), (70, 64));
}

#[tokio::test]
async fn half_an_answer_keeps_its_words_and_nothing_that_would_be_refused() {
    let ending = |reason: &str| {
        json!({ "type": "response.incomplete", "response": { "status": "incomplete", "incomplete_details": { "reason": reason } } })
    };
    for (reason, stop) in [("max_output_tokens", StopReason::MaxTokens), ("content_filter", StopReason::Refusal)] {
        let ending = ending(reason);
        let fake = Fake::start(move |_, _| {
            stream(&[reasoning("rs"), message("msg", "Start with"), call("a", "mod_details", "{")], ending.clone())
        })
        .await;
        let done = ask(&fake.client(Preset::OpenAi)).await.unwrap();
        assert_eq!(done.stop_reason, stop);
        assert!(matches!(done.content.as_slice(), [Block::Text { text, extra }] if text == "Start with" && extra.is_empty()));
    }
}

#[tokio::test]
async fn failures_inside_a_stream_are_reported() {
    let failed = json!({ "type": "response.failed", "response": { "error": { "code": "server_error", "message": "raw" } } });
    let fake = Fake::start(move |_, _| stream(&[], failed.clone())).await;
    assert_eq!(ask(&fake.client(Preset::OpenAi)).await.unwrap_err(), AssistantError::Overloaded);
    assert_eq!(fake.requests(), 3);

    let error = json!({ "type": "error", "code": "context_length_exceeded", "message": "raw" });
    let fake = Fake::start(move |_, _| stream(&[], error.clone())).await;
    assert_eq!(ask(&fake.client(Preset::OpenAi)).await.unwrap_err(), AssistantError::TooLong);

    // The connection dropped before the answer was confirmed.
    let fake = Fake::start(|_, _| stream(&[message("msg", "Maybe")], json!({ "type": "response.in_progress" }))).await;
    assert_eq!(ask(&fake.client(Preset::OpenAi)).await.unwrap_err(), AssistantError::Incomplete);
}

#[tokio::test]
async fn items_listed_only_at_the_end_still_count() {
    let fake = Fake::start(|_, _| {
        sse(&[json!({ "type": "response.completed", "response": { "output": [message("msg", "Hello.")] } })])
    })
    .await;
    let done = ask(&fake.client(Preset::OpenCode).with_wire(Wire::Responses)).await.unwrap();
    assert!(matches!(done.content.as_slice(), [Block::Text { text, .. }] if text == "Hello."));
    assert_eq!(fake.first_request().await.url.path(), "/openai/v1/responses");
}

#[tokio::test]
async fn two_messages_in_one_answer_get_space_between_them() {
    let fake = Fake::start(|_, _| stream(&[message("a", "First."), message("b", "Second.")], completed())).await;
    let mut seen = String::new();
    fake.client(Preset::OpenAi)
        .stream_turn(MODEL, "s", &question(), &mut |piece| {
            if let StreamPiece::Text(text) = piece {
                seen.push_str(&text);
            }
        })
        .await
        .unwrap();
    assert_eq!(seen, "First.\n\nSecond.");
}
