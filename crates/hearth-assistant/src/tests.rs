use crate::{Message, StreamPiece};
use crate::schema::validate;
use crate::sse::SseParser;
use crate::tools::{find_tool, tools};
use crate::{
    AssistantError, Client, DECLINED, DEFAULT_MODEL, MAX_TOOL_ROUNDS, MODELS, RunOutcome, StopKind,
    ToolFuture, declined_result, known_model, plausible_api_key, redact_paths, run_turn,
    system_prompt, tool_result_message,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn ev(event: &str, data: Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

fn text_stream(text: &str, stop: &str) -> String {
    format!(
        "{}{}{}{}{}{}",
        ev(
            "message_start",
            json!({"type":"message_start","message":{"id":"msg","type":"message","role":"assistant","content":[],"model":"claude-opus-5-5","stop_reason":null,"usage":{"input_tokens":11,"output_tokens":1,"cache_read_input_tokens":9,"cache_creation_input_tokens":2}}})
        ),
        ev(
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})
        ),
        ev(
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}})
        ),
        ev(
            "content_block_stop",
            json!({"type":"content_block_stop","index":0})
        ),
        ev(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":stop,"stop_sequence":null},"usage":{"output_tokens":3}})
        ),
        ev("message_stop", json!({"type":"message_stop"})),
    )
}

fn tool_stream(calls: &[(&str, &str, &str)], signature: &str) -> String {
    let mut out = ev(
        "message_start",
        json!({"type":"message_start","message":{"id":"msg","type":"message","role":"assistant","content":[],"model":"claude-opus-5-5","stop_reason":null,"usage":{"input_tokens":5,"output_tokens":1,"cache_read_input_tokens":6,"cache_creation_input_tokens":0}}}),
    );
    out.push_str(&ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}})));
    out.push_str(&ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Looking."}})));
    out.push_str(&ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":signature}})));
    out.push_str(&ev(
        "content_block_stop",
        json!({"type":"content_block_stop","index":0}),
    ));
    for (offset, (id, name, partial)) in calls.iter().enumerate() {
        let index = offset + 1;
        out.push_str(&ev("content_block_start", json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}})));
        out.push_str(&ev("content_block_delta", json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":partial}})));
        out.push_str(&ev(
            "content_block_stop",
            json!({"type":"content_block_stop","index":index}),
        ));
    }
    out.push_str(&ev("ping", json!({"type":"ping"})));
    out.push_str(&ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":12}})));
    out.push_str(&ev("message_stop", json!({"type":"message_stop"})));
    out
}

fn sse_ok(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

type NextReply = dyn Fn(usize, &Value) -> ResponseTemplate + Send + Sync;

struct Script {
    bodies: Arc<Mutex<Vec<Value>>>,
    hits: AtomicUsize,
    next: Box<NextReply>,
}

impl Respond for Script {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let n = self.hits.fetch_add(1, Ordering::SeqCst);
        self.bodies.lock().expect("bodies").push(body.clone());
        (self.next)(n, &body)
    }
}

async fn mount(
    next: impl Fn(usize, &Value) -> ResponseTemplate + Send + Sync + 'static,
) -> (MockServer, Arc<Mutex<Vec<Value>>>, Arc<AtomicUsize>) {
    let server = MockServer::start().await;
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let hits = Arc::new(AtomicUsize::new(0));
    let script = Script {
        bodies: bodies.clone(),
        hits: AtomicUsize::new(0),
        next: Box::new(next),
    };
    // Keep a parallel counter: Script owns its own. Expose bodies only.
    let _ = &hits;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(script)
        .mount(&server)
        .await;
    (server, bodies, hits)
}

fn host_ok(calls: Arc<AtomicUsize>) -> impl Fn(String, Value) -> ToolFuture + Send + Sync {
    move |name: String, input: Value| {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(json!({"tool": name, "ok": true, "input": input})) })
    }
}

fn user_message() -> Vec<Message> {
    vec![Message::user("Why does the main menu crash?")]
}

const KEY: &str = "sk-ant-test-key-0123456789";

#[tokio::test]
async fn a_stream_without_message_stop_is_incomplete() {
    let (server, _, _) = mount(|_, _| {
        let body = text_stream("Partial answer", "end_turn");
        sse_ok(body.split("event: message_stop").next().unwrap().into())
    })
    .await;
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    assert!(client.complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {}).await.is_err());
}

#[tokio::test]
async fn truncated_tool_use_does_not_poison_the_next_request() {
    let (server, _, _) = mount(|_, _| {
        sse_ok(tool_stream(&[("toolu_cut", "mod_details", "{")], "sig")
            .replace("\"stop_reason\":\"tool_use\"", "\"stop_reason\":\"max_tokens\""))
    }).await;
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let calls = Arc::new(AtomicUsize::new(0));
    run_turn(&client, DEFAULT_MODEL, "s", &mut messages, &mut 0, &host_ok(calls.clone()), &mut |_| {}).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!serde_json::to_string(&messages).unwrap().contains("toolu_cut"));
}

#[test]
fn keys_models_and_prompt_stay_stable() {
    assert!(plausible_api_key(KEY));
    assert!(!plausible_api_key("sk-ant-short"));
    assert!(!plausible_api_key("sk-ant-has a space in it here"));
    assert!(!plausible_api_key("https://example.test/not-a-key-at-all"));
    assert_eq!(known_model("claude-sonnet-5-5"), Some("claude-sonnet-5-5"));
    assert_eq!(known_model("claude-opus-5-5-20260101"), None);
    assert_eq!(DEFAULT_MODEL, MODELS[0].id);
    let prompt = system_prompt("Skyrim Special Edition");
    assert_eq!(prompt, system_prompt("Skyrim Special Edition"));
    assert!(prompt.contains("Skyrim Special Edition"));
    assert!(prompt.contains("hardlink"));
    assert!(!prompt.contains("__GAME__"));
    assert!(
        prompt.len() > 3000 && prompt.len() < 9000,
        "prompt length {}",
        prompt.len()
    );
    let names: Vec<&str> = tools().iter().map(|tool| tool.name).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    assert!(
        tools()
            .iter()
            .any(|tool| tool.name == "install_nexus_file" && tool.confirm)
    );
    assert!(
        tools()
            .iter()
            .any(|tool| tool.name == "list_mods" && !tool.confirm)
    );
}

#[test]
fn schema_rejects_extra_fields_and_truncated_shapes() {
    let schema = find_tool("install_nexus_file").unwrap().schema();
    assert!(
        validate(
            schema,
            &json!({"mod_id": 1, "file_id": 2, "name": "SkyUI", "version": "5.2"})
        )
        .is_ok()
    );
    assert!(
        validate(
            schema,
            &json!({"mod_id": 1, "file_id": 2, "name": "SkyUI", "version": "5.2", "extra": true})
        )
        .is_err()
    );
    assert!(
        validate(
            schema,
            &json!({"mod_id": 1.5, "file_id": 2, "name": "SkyUI", "version": ""})
        )
        .is_err()
    );
    assert!(validate(find_tool("list_mods").unwrap().schema(), &json!({})).is_ok());
    assert!(
        validate(
            find_tool("list_mods").unwrap().schema(),
            &json!({"nope": 1})
        )
        .is_err()
    );
}

#[test]
fn redacts_folder_prefixes_without_touching_the_rest() {
    let prefixes = vec!["D:\\Games\\Example".into(), "D:\\Hearth".into()];
    let line = r"WARN load D:\Games\Example\Data\plugin.esp and D:/Hearth/logs/hearth.log ok";
    let cleaned = redact_paths(line, &prefixes);
    assert_eq!(
        cleaned,
        "WARN load <user>\\Data\\plugin.esp and <user>/logs/hearth.log ok"
    );
    assert!(!cleaned.contains("Example"));
}

#[test]
fn sse_parser_rejoins_a_split_chunk() {
    let raw = text_stream("Hello", "end_turn");
    let cut = raw.len() / 2;
    let mut parser = SseParser::default();
    let mut events = parser.push(&raw[..cut]);
    events.extend(parser.push(&raw[cut..]));
    events.extend(parser.finish());
    assert!(
        events
            .iter()
            .any(|event| event.event == "content_block_delta" && event.data.contains("Hello"))
    );
    assert!(events.iter().any(|event| event.data.contains("end_turn")));
}

#[tokio::test]
async fn request_shape_is_fixed_and_streams_text() {
    let (server, bodies, _) =
        mount(|_, _| sse_ok(text_stream("SkyUI needs the script extender.", "end_turn"))).await;
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    assert!(!format!("{client:?}").contains("sk-ant"));
    let mut seen = String::new();
    let mut messages = user_message();
    let host = host_ok(Arc::new(AtomicUsize::new(0)));
    let mut rounds = 0;
    let outcome = run_turn(
        &client,
        "claude-opus-5-5",
        &system_prompt("Skyrim Special Edition"),
        &mut messages,
        &mut rounds,
        &host,
        &mut |piece| {
            if let StreamPiece::Text(text) = piece {
                seen.push_str(&text);
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        RunOutcome::Finished {
            stop: StopKind::EndTurn,
            notice: None
        }
    ));
    assert_eq!(seen, "SkyUI needs the script extender.");
    let body = bodies.lock().unwrap()[0].clone();
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["max_tokens"], 64000);
    assert_eq!(body["stream"], true);
    assert_eq!(
        body["thinking"],
        json!({"type": "adaptive", "display": "summarized"})
    );
    assert_eq!(body["output_config"], json!({"effort": "medium"}));
    assert_eq!(body["cache_control"], json!({"type": "ephemeral"}));
    assert_eq!(body["fallbacks"], "default");
    assert!(body.get("temperature").is_none());
    assert!(body.get("top_p").is_none());
    assert!(body.get("top_k").is_none());
    assert!(body.get("tool_choice").is_none());
    let tool_names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let mut sorted = tool_names.clone();
    sorted.sort();
    assert_eq!(tool_names, sorted);
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["strict"] == true && tool["eager_input_streaming"] == true)
    );
    assert!(!body.to_string().contains(KEY));
    let requests = server.received_requests().await.unwrap();
    let headers = &requests[0].headers;
    assert_eq!(headers.get("x-api-key").unwrap().to_str().unwrap(), KEY);
    assert_eq!(
        headers.get("anthropic-version").unwrap().to_str().unwrap(),
        "2026-10-21"
    );
    assert_eq!(
        headers.get("anthropic-beta").unwrap().to_str().unwrap(),
        "server-side-fallback-2026-07-01"
    );
}

#[tokio::test]
async fn echoes_thinking_and_batches_tool_results() {
    let (server, bodies, _) = mount(|n, _| {
        if n == 0 {
            sse_ok(tool_stream(
                &[
                    ("toolu_a", "list_mods", "{}"),
                    ("toolu_b", "list_health", "{}"),
                ],
                "sig-keep",
            ))
        } else {
            sse_ok(text_stream("Nothing is enabled.", "end_turn"))
        }
    })
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let host = host_ok(calls.clone());
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "system",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        RunOutcome::Finished {
            stop: StopKind::EndTurn,
            ..
        }
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let second = &bodies.lock().unwrap()[1];
    let assistant = &second["messages"][1]["content"];
    assert_eq!(assistant[0]["type"], "thinking");
    assert_eq!(assistant[0]["thinking"], "Looking.");
    assert_eq!(assistant[0]["signature"], "sig-keep");
    let results = &second["messages"][2];
    assert_eq!(results["role"], "user");
    assert_eq!(results["content"].as_array().unwrap().len(), 2);
    assert_eq!(results["content"][0]["type"], "tool_result");
    assert_eq!(results["content"][0]["is_error"], false);
    assert_eq!(results["content"][1]["tool_use_id"], "toolu_b");
}

#[tokio::test]
async fn invalid_tool_input_is_an_error_and_does_not_run() {
    let (server, bodies, _) = mount(|n, _| {
        if n == 0 {
            sse_ok(tool_stream(&[("toolu_bad", "list_mods", "{")], "sig"))
        } else {
            sse_ok(text_stream("I need a better look.", "end_turn"))
        }
    })
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let host = host_ok(calls.clone());
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let result = &bodies.lock().unwrap()[1]["messages"][2]["content"][0];
    assert_eq!(result["is_error"], true);
    assert!(!result["content"].as_str().unwrap().starts_with('{'));
}

#[tokio::test]
async fn confirm_tools_pause_until_the_user_decides() {
    let (server, bodies, _) = mount(|n, _| {
        if n == 0 {
            sse_ok(tool_stream(
                &[
                    ("toolu_read", "list_mods", "{}"),
                    (
                        "toolu_install",
                        "install_nexus_file",
                        r#"{"mod_id":12604,"file_id":35407,"name":"SkyUI","version":"5.2"}"#,
                    ),
                ],
                "sig",
            ))
        } else {
            sse_ok(text_stream("Okay, leaving it.", "end_turn"))
        }
    })
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let host = host_ok(calls.clone());
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    let RunOutcome::NeedsConfirm { slots } = outcome else {
        panic!("expected a pause");
    };
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(slots[0].result.is_some());
    assert!(slots[1].result.is_none());
    assert_eq!(slots[1].name, "install_nexus_file");
    let mut results = Vec::new();
    for slot in slots {
        if let Some(result) = slot.result {
            results.push(result);
        } else {
            results.push(declined_result(slot.tool_use_id));
        }
    }
    messages.push(tool_result_message(&results));
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        RunOutcome::Finished {
            stop: StopKind::EndTurn,
            ..
        }
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sent = bodies.lock().unwrap()[1].to_string();
    assert!(sent.contains(DECLINED));
    assert_eq!(DECLINED, "The user declined.");
}

#[tokio::test]
async fn a_failed_tool_is_returned_and_not_dropped() {
    let (server, bodies, _) = mount(|n, _| {
        if n == 0 {
            sse_ok(tool_stream(
                &[("toolu_m", "mod_details", r#"{"mod_id":4}"#)],
                "sig",
            ))
        } else {
            sse_ok(text_stream("That mod is not installed.", "end_turn"))
        }
    })
    .await;
    let host = |name: String, _input: Value| -> ToolFuture {
        Box::pin(async move {
            let _ = name;
            Err("No mod with that id.".into())
        })
    };
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    let result = &bodies.lock().unwrap()[1]["messages"][2]["content"][0];
    assert_eq!(result["is_error"], true);
    assert_eq!(result["content"], "No mod with that id.");
}

#[tokio::test]
async fn stops_after_twenty_tool_rounds() {
    let (server, _, _) =
        mount(|_, _| sse_ok(tool_stream(&[("toolu_loop", "list_mods", "{}")], "sig"))).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let host = host_ok(calls.clone());
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    match outcome {
        RunOutcome::Finished {
            stop: StopKind::Stopped,
            notice: Some(text),
        } => assert!(text.contains("several steps")),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), MAX_TOOL_ROUNDS as usize);
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        MAX_TOOL_ROUNDS as usize
    );
}

#[tokio::test]
async fn pause_turn_continues_and_special_stops_are_explained() {
    let (server, _, _) = mount(|n, _| {
        if n == 0 {
            sse_ok(text_stream("One moment.", "pause_turn"))
        } else {
            sse_ok(text_stream("All set.", "end_turn"))
        }
    })
    .await;
    let host = host_ok(Arc::new(AtomicUsize::new(0)));
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let mut messages = user_message();
    let mut rounds = 0;
    let mut text = String::new();
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut rounds,
        &host,
        &mut |piece| {
            if let StreamPiece::Text(bit) = piece {
                text.push_str(&bit);
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        RunOutcome::Finished {
            stop: StopKind::EndTurn,
            ..
        }
    ));
    assert_eq!(text, "One moment.All set.");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    let (limited, _, _) = mount(|_, _| sse_ok(text_stream("partial", "max_tokens"))).await;
    let client = Client::for_tests(KEY, &limited.uri()).unwrap();
    let mut messages = user_message();
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut 0,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    match outcome {
        RunOutcome::Finished {
            stop: StopKind::MaxTokens,
            notice: Some(text),
        } => assert!(text.contains("cut off")),
        other => panic!("unexpected {other:?}"),
    }

    let (refused, _, _) = mount(|_, _| sse_ok(text_stream("", "refusal"))).await;
    let client = Client::for_tests(KEY, &refused.uri()).unwrap();
    let mut messages = user_message();
    let outcome = run_turn(
        &client,
        DEFAULT_MODEL,
        "s",
        &mut messages,
        &mut 0,
        &host,
        &mut |_| {},
    )
    .await
    .unwrap();
    match outcome {
        RunOutcome::Finished {
            stop: StopKind::Refusal,
            notice: Some(text),
        } => {
            assert_eq!(text, "I can't help with that one.");
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn http_errors_use_fixed_sentences() {
    let unauthorized = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(r#"{"error":{"message":"bad key raw"}}"#),
        )
        .mount(&unauthorized)
        .await;
    let client = Client::for_tests(KEY, &unauthorized.uri()).unwrap();
    let err = client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        err.user_message(),
        "Your Anthropic API key was rejected. Check it in Settings."
    );
    assert!(!err.user_message().contains("bad key"));
    assert!(!err.user_message().contains('{'));

    let limited = MockServer::start().await;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |request: &Request| {
            let _ = request;
            let n = hits2.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "0")
                    .set_body_string("{}")
            } else {
                sse_ok(text_stream("later", "end_turn"))
            }
        })
        .mount(&limited)
        .await;
    let client = Client::for_tests(KEY, &limited.uri()).unwrap();
    client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let still = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .mount(&still)
        .await;
    let client = Client::for_tests(KEY, &still.uri()).unwrap();
    let err = client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, AssistantError::RateLimited { .. }));
    assert!(err.user_message().contains("limiting"));

    let down = MockServer::start().await;
    let downs = Arc::new(AtomicUsize::new(0));
    let downs2 = downs.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |_: &Request| {
            downs2.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(529).set_body_string(r#"{"error":{"message":"overloaded raw"}}"#)
        })
        .mount(&down)
        .await;
    let client = Client::for_tests(KEY, &down.uri()).unwrap();
    let err = client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap_err();
    assert_eq!(downs.load(Ordering::SeqCst), 3);
    assert_eq!(
        err.user_message(),
        "Anthropic is having trouble right now. Try again in a little while."
    );
    assert!(!err.user_message().contains("overloaded raw"));

    let flaky = MockServer::start().await;
    let flaky_hits = Arc::new(AtomicUsize::new(0));
    let flaky2 = flaky_hits.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |_: &Request| {
            let n = flaky2.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                ResponseTemplate::new(500)
            } else {
                sse_ok(text_stream("back", "end_turn"))
            }
        })
        .mount(&flaky)
        .await;
    let client = Client::for_tests(KEY, &flaky.uri()).unwrap();
    client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(flaky_hits.load(Ordering::SeqCst), 2);

    let offline = Client::for_tests(KEY, "http://127.0.0.1:1").unwrap();
    let err = offline
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        err.user_message(),
        "Can't reach Anthropic. Check your internet connection."
    );
}

#[tokio::test(flavor = "current_thread")]
async fn logs_cache_read_tokens_at_debug() {
    use tracing::field::{Field, Visit};
    use tracing::level_filters::LevelFilter;
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    struct Grab(Arc<Mutex<Option<u64>>>);
    struct Saw(Option<u64>);
    impl Visit for Saw {
        fn record_u64(&mut self, field: &Field, value: u64) {
            if field.name() == "cache_read_input_tokens" {
                self.0 = Some(value);
            }
        }
        fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
    }
    impl Subscriber for Grab {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn max_level_hint(&self) -> Option<LevelFilter> {
            Some(LevelFilter::TRACE)
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut saw = Saw(None);
            event.record(&mut saw);
            if let Some(value) = saw.0 {
                *self.0.lock().unwrap() = Some(value);
            }
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    let (server, _, _) = mount(|_, _| sse_ok(text_stream("hi", "end_turn"))).await;
    let slot = Arc::new(Mutex::new(None));
    let _guard = tracing::subscriber::set_default(Grab(slot.clone()));
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    client
        .complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {})
        .await
        .unwrap();
    drop(_guard);
    assert_eq!(*slot.lock().unwrap(), Some(9));
}

#[tokio::test]
async fn anthropic_reports_models_that_reject_tools() {
    let (server, _, _) = mount(|_, _| {
        ResponseTemplate::new(400).set_body_json(json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": "This model does not support tools." }
        }))
    }).await;
    let client = Client::for_tests(KEY, &server.uri()).unwrap();
    let error = client.complete(DEFAULT_MODEL, "s", &user_message(), &mut |_| {}).await.unwrap_err();
    assert_eq!(error, AssistantError::ToolsUnsupported);
}
