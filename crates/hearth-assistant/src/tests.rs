//! Whole requests and answers against a fake provider on this PC.

mod chat_completions;
mod messages;
mod responses;
mod turn;

use crate::schema::validate;
use crate::sse::SseParser;
use crate::tools::find_tool;
use crate::{Client, Message, Preset, ToolFuture, can_dispatch, redact_paths};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const KEY: &str = "fixture-key-0123456789";

type NextReply = dyn Fn(usize, &Value) -> ResponseTemplate + Send + Sync;

/// Answers each POST with whatever the test decides, and keeps the bodies.
struct Script {
    bodies: Arc<Mutex<Vec<Value>>>,
    next: Box<NextReply>,
}

impl Respond for Script {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let mut bodies = self.bodies.lock().unwrap();
        bodies.push(body.clone());
        (self.next)(bodies.len() - 1, &body)
    }
}

struct Fake {
    server: MockServer,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl Fake {
    async fn start(next: impl Fn(usize, &Value) -> ResponseTemplate + Send + Sync + 'static) -> Self {
        let server = MockServer::start().await;
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let script = Script { bodies: bodies.clone(), next: Box::new(next) };
        Mock::given(method("POST")).respond_with(script).mount(&server).await;
        Self { server, bodies }
    }

    fn client(&self, preset: Preset) -> Client {
        Client::new(preset, Some(&self.server.uri()), Some(KEY)).unwrap().without_waits()
    }

    fn body(&self, index: usize) -> Value {
        self.bodies.lock().unwrap()[index].clone()
    }

    fn requests(&self) -> usize {
        self.bodies.lock().unwrap().len()
    }

    async fn first_request(&self) -> Request {
        self.server.received_requests().await.unwrap().remove(0)
    }
}

/// Events as `data:` lines, which is all any of the formats needs.
fn sse(frames: &[Value]) -> ResponseTemplate {
    let events: String = frames.iter().map(|frame| format!("data: {frame}\n\n")).collect();
    ResponseTemplate::new(200).set_body_raw(events, "text/event-stream")
}

fn host_ok(calls: Arc<AtomicUsize>) -> impl Fn(String, Value) -> ToolFuture + Send + Sync {
    move |name: String, input: Value| {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(json!({ "tool": name, "input": input })) })
    }
}

fn question() -> Vec<Message> {
    vec![Message::user("Why does the main menu crash?")]
}

#[test]
fn only_matching_calls_can_run() {
    let input = json!({ "mod_id": 1, "enabled": true });
    assert!(can_dispatch("set_mod_enabled", &input, true));
    // A tool that changes something never runs as if it only read.
    assert!(!can_dispatch("set_mod_enabled", &input, false));
    assert!(!can_dispatch("list_mods", &json!({}), true));
    assert!(can_dispatch("list_mods", &json!({}), false));
    assert!(!can_dispatch("set_mod_enabled", &json!({ "mod_id": 0, "enabled": true }), true));
    assert!(!can_dispatch("delete_everything", &json!({}), true));
}

#[test]
fn schema_problems_say_what_to_change() {
    let schema = find_tool("set_mod_enabled").unwrap().schema();
    for (input, problem) in [
        (json!({ "mod_id": 1 }), "input.enabled is missing"),
        (json!({ "mod_id": 1.5, "enabled": true }), "input.mod_id must be a whole number"),
        (json!({ "mod_id": 0, "enabled": true }), "input.mod_id is too small"),
        (json!({ "mod_id": 1, "enabled": "yes" }), "input.enabled must be true or false"),
        (json!({ "mod_id": 1, "enabled": true, "now": 1 }), "input.now isn't something this tool takes"),
        (json!([]), "input must be an object"),
    ] {
        assert_eq!(validate(schema, &input).unwrap_err(), problem);
    }
}

#[test]
fn redacts_folder_prefixes_without_touching_the_rest() {
    let prefixes = vec!["D:\\Games\\Example".into(), "D:\\Hearth".into()];
    let line = r"WARN load D:\Games\Example\Data\plugin.esp and D:/Hearth/logs/hearth.log ok";
    let cleaned = redact_paths(line, &prefixes);
    assert_eq!(cleaned, "WARN load <user>\\Data\\plugin.esp and <user>/logs/hearth.log ok");
    assert!(!cleaned.contains("Example"));
}

#[test]
fn sse_events_survive_any_split() {
    let raw = "event: one\r\ndata: {\"a\":1}\r\n\r\n: keep-alive\n\ndata: {\"b\":\ndata: 2}\n\ndata: [DONE]\n\n";
    let whole = SseParser::default().push(raw);
    assert_eq!(whole.iter().map(|event| event.data.as_str()).collect::<Vec<_>>(), ["{\"a\":1}", "{\"b\":\n2}", "[DONE]"]);
    assert_eq!(whole[0].event, "one");
    for cut in 0..raw.len() {
        let mut parser = SseParser::default();
        let mut events = parser.push(&raw[..cut]);
        events.extend(parser.push(&raw[cut..]));
        events.extend(parser.finish());
        assert_eq!(events, whole, "split at {cut}");
    }
}
