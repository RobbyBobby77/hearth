//! One HTTP client for every provider: addresses, headers, retries and the
//! streaming loop. What goes in a request and how an answer is put back
//! together is up to the format's own module.

use crate::error::classify;
use crate::models::{ModelOption, parse_models};
use crate::preset::{Preset, Wire, compatible_base};
use crate::provider::{Completion, Message, Provider, ProviderTurn, StreamPiece};
use crate::sse::SseParser;
use crate::{AssistantError, chat_completions, history, messages, responses, tools};
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use reqwest::{RequestBuilder, Response, Url};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;
const MAX_ERROR_BYTES: usize = 64 * 1024;
const MAX_RETRY_WAIT: u64 = 60;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest silence before an answer counts as lost. A model on this PC can
/// spend minutes loading and reading the chat before its first word.
const REMOTE_SILENCE: Duration = Duration::from_secs(180);
const LOCAL_SILENCE: Duration = Duration::from_secs(900);

/// Puts one streamed answer back together.
pub(crate) trait Assembler: Send {
    /// Takes one event. `Ok(true)` means the answer is complete.
    fn push(&mut self, data: &str, emit: &mut dyn FnMut(StreamPiece)) -> Result<bool, AssistantError>;
    fn finish(self: Box<Self>) -> Result<Completion, AssistantError>;
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    preset: Preset,
    base: String,
    /// Marked sensitive, so it can't end up in a log.
    key: Option<HeaderValue>,
    wire: Wire,
    session: Option<HeaderValue>,
    backoff: [Duration; 2],
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("preset", &self.preset)
            .field("wire", &self.wire)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// `base` replaces the provider's own address: a custom server, or a
    /// fixture on this PC in tests.
    pub fn new(preset: Preset, base: Option<&str>, key: Option<&str>) -> Result<Self, AssistantError> {
        let base = compatible_base(base.or(preset.base()).ok_or(AssistantError::InvalidEndpoint)?)?;
        let key = key.map(str::trim).filter(|key| !key.is_empty() && !preset.local());
        if key.is_none() && preset.requires_key() {
            return Err(AssistantError::Unauthorized);
        }
        let on_this_pc = is_loopback(&base);
        let mut http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(if on_this_pc { LOCAL_SILENCE } else { REMOTE_SILENCE })
            // A redirect would carry the key and the chat somewhere else.
            .redirect(reqwest::redirect::Policy::none());
        if on_this_pc {
            http = http.no_proxy();
        }
        Ok(Self {
            http: http.build().map_err(|_| AssistantError::Network)?,
            preset,
            base: base.as_str().trim_end_matches('/').to_string(),
            key: key.map(|key| key_header(preset, key)).transpose()?,
            wire: preset.wire_for(""),
            session: None,
            backoff: [Duration::from_millis(400), Duration::from_millis(1200)],
        })
    }

    /// The format the chosen model needs.
    pub fn with_wire(mut self, wire: Wire) -> Self {
        self.wire = wire;
        self
    }

    /// A random name for this chat, which OpenCode uses to reach the same
    /// cache each time. It says nothing about the player.
    pub fn with_session(mut self, id: &str) -> Self {
        self.session = HeaderValue::from_str(id).ok();
        self
    }

    #[cfg(test)]
    pub(crate) fn without_waits(mut self) -> Self {
        self.backoff = [Duration::ZERO; 2];
        self
    }

    /// Names everything a chat's private notes depend on. When it changes,
    /// the chat needs [`history::detach`] before it goes on.
    pub fn fingerprint(&self, model: &str, system: &str) -> String {
        let tools: String = tools::tools()
            .iter()
            .map(|tool| format!("{}\n{}\n{}\n", tool.name, tool.description, tool.schema()))
            .collect();
        let wire = format!("{:?}", self.wire);
        history::fingerprint(&[self.preset.id(), &self.base, &wire, model, system, &tools])
    }

    /// The models this key can use, best choices first.
    pub async fn models(&self) -> Result<Vec<ModelOption>, AssistantError> {
        let mut request = self.http.get(self.url(self.preset.models_path())).timeout(LIST_TIMEOUT);
        match self.preset {
            Preset::Anthropic => request = request.query(&[("limit", "1000")]),
            // https://openrouter.ai/docs/api/api-reference/models/list-all-models-and-their-properties
            Preset::OpenRouter => request = request.query(&[("supported_parameters", "tools")]),
            _ => {}
        }
        let list = async {
            let response = accepted(self.identify(request).send().await).await?;
            let body = read_bounded(response, MAX_ANSWER_BYTES).await?;
            serde_json::from_slice::<Value>(&body).map_err(|_| AssistantError::Incomplete)
        }
        .await;
        match list {
            // Nothing that answers like an AI service is listening there.
            Err(AssistantError::ModelNotFound | AssistantError::Incomplete) if self.preset == Preset::Custom => {
                Err(AssistantError::InvalidEndpoint)
            }
            list => parse_models(self.preset, &list?),
        }
    }

    /// Checks a key without spending anything. Loading the model list does
    /// that for most providers, but these two show their lists to anyone.
    pub async fn check_key(&self) -> Result<(), AssistantError> {
        match self.preset {
            // https://openrouter.ai/docs/api_reference/limits
            Preset::OpenRouter => {
                accepted(self.identify(self.http.get(self.url("key")).timeout(LIST_TIMEOUT)).send().await).await?;
            }
            // Ollama has no address for this, but it looks at the key before
            // anything else. Without messages there's nothing to run.
            Preset::OllamaCloud => {
                let models = self.models().await?;
                let Some(model) = models.first() else { return Ok(()) };
                let ask = self.http.post(self.url(self.preset.chat_path(self.wire))).timeout(LIST_TIMEOUT);
                let ask = ask.json(&json!({ "model": model.id, "messages": [] }));
                let answer = accepted(self.identify(ask).send().await).await;
                // Complaining about the missing messages means the key is fine.
                if answer.is_err_and(|error| error == AssistantError::Unauthorized) {
                    return Err(AssistantError::Unauthorized);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }

    fn identify(&self, request: RequestBuilder) -> RequestBuilder {
        let mut request = request.header(USER_AGENT, concat!("Hearth/", env!("CARGO_PKG_VERSION")));
        if let Some(key) = &self.key {
            let header = if self.preset == Preset::Anthropic { "x-api-key" } else { AUTHORIZATION.as_str() };
            request = request.header(header, key.clone());
        }
        match self.preset {
            Preset::Anthropic => request = request.header("anthropic-version", messages::VERSION),
            Preset::OpenRouter => {
                // https://openrouter.ai/docs/app-attribution
                request = request
                    .header("HTTP-Referer", "https://github.com/RobbyBobby77/hearth")
                    .header("X-Title", "Hearth Mod Manager");
            }
            _ => {}
        }
        request
    }

    async fn complete(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
        on_event: &mut (dyn FnMut(StreamPiece) + Send),
    ) -> Result<Completion, AssistantError> {
        let mut backoff = self.backoff.iter();
        let mut waited_for_limit = false;
        loop {
            // Once words are on screen, trying again would show them twice.
            let mut emitted = false;
            let mut relay = |piece: StreamPiece| {
                emitted = true;
                on_event(piece);
            };
            let outcome = self.once(model, system, messages, &mut relay).await;
            let wait = match &outcome {
                Err(AssistantError::Overloaded) if !emitted => backoff.next().copied(),
                Err(AssistantError::RateLimited { retry_after_secs: Some(secs) })
                    if !emitted && !waited_for_limit && *secs <= MAX_RETRY_WAIT =>
                {
                    waited_for_limit = true;
                    Some(Duration::from_secs(*secs))
                }
                _ => None,
            };
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => {
                    if let Ok(done) = &outcome {
                        log_usage(self.preset, done);
                    }
                    return outcome;
                }
            }
        }
    }

    async fn once(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
        on_event: &mut (dyn FnMut(StreamPiece) + Send),
    ) -> Result<Completion, AssistantError> {
        let mut request = self.identify(self.http.post(self.url(self.preset.chat_path(self.wire))));
        let (body, mut assembler): (Value, Box<dyn Assembler>) = match self.wire {
            Wire::Messages => {
                let direct = self.preset == Preset::Anthropic;
                if direct && messages::falls_back(model) {
                    request = request.header("anthropic-beta", messages::FALLBACK_BETA);
                }
                (messages::request_body(model, system, messages, direct), Box::<messages::MessagesStream>::default())
            }
            Wire::Responses => {
                (responses::request_body(model, system, messages), Box::<responses::ResponsesStream>::default())
            }
            Wire::ChatCompletions => (
                chat_completions::request_body(self.preset, model, system, messages),
                Box::new(chat_completions::ChatStream::new(self.preset)),
            ),
        };
        if self.preset == Preset::OpenCode
            && let Some(session) = &self.session
        {
            request = request.header("x-opencode-session", session.clone());
        }
        let response = accepted(request.header(ACCEPT, "text/event-stream").json(&body).send().await).await?;
        let mut parser = SseParser::default();
        let mut stream = response.bytes_stream();
        let mut received = 0usize;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| AssistantError::Network)?;
            received = received.saturating_add(chunk.len());
            if received > MAX_ANSWER_BYTES {
                return Err(AssistantError::Incomplete);
            }
            for event in parser.push(&chunk) {
                if event.data.trim() == "[DONE]" || assembler.push(&event.data, on_event)? {
                    return assembler.finish();
                }
            }
        }
        for event in parser.finish() {
            if event.data.trim() == "[DONE]" || assembler.push(&event.data, on_event)? {
                break;
            }
        }
        assembler.finish()
    }
}

impl Provider for Client {
    fn stream_turn<'a>(
        &'a self,
        model: &'a str,
        system: &'a str,
        messages: &'a [Message],
        on_event: &'a mut (dyn FnMut(StreamPiece) + Send),
    ) -> ProviderTurn<'a> {
        Box::pin(self.complete(model, system, messages, on_event))
    }
}

fn key_header(preset: Preset, key: &str) -> Result<HeaderValue, AssistantError> {
    let value = if preset == Preset::Anthropic { key.to_string() } else { format!("Bearer {key}") };
    let mut header = HeaderValue::from_str(&value).map_err(|_| AssistantError::Unauthorized)?;
    header.set_sensitive(true);
    Ok(header)
}

fn is_loopback(url: &Url) -> bool {
    // `compatible_base` only lets plain HTTP through for this PC.
    url.scheme() == "http"
}

/// The response if the request worked, or what went wrong.
async fn accepted(sent: Result<Response, reqwest::Error>) -> Result<Response, AssistantError> {
    let response = sent.map_err(|_| AssistantError::Network)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    // A provider that says not to retry means it: a spending limit, not a
    // busy moment.
    let final_answer = response.headers().get("x-should-retry").is_some_and(|value| value == "false");
    let wait = retry_after(response.headers()).filter(|_| !final_answer);
    let body = read_bounded(response, MAX_ERROR_BYTES).await.unwrap_or_default();
    tracing::debug!(status = status.as_u16(), "assistant request refused");
    Err(classify(status.as_u16(), wait, &String::from_utf8_lossy(&body)))
}

async fn read_bounded(response: Response, limit: usize) -> Result<Vec<u8>, AssistantError> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| AssistantError::Network)?;
        if body.len() + chunk.len() > limit {
            return Err(AssistantError::Incomplete);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Seconds to wait, from either form of the header.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse::<f64>() {
        return (seconds >= 0.0).then(|| seconds.ceil() as u64);
    }
    let when = httpdate::parse_http_date(raw).ok()?;
    let wait = when.duration_since(std::time::SystemTime::now()).unwrap_or_default();
    Some(wait.as_secs() + u64::from(wait.subsec_nanos() != 0))
}

fn log_usage(preset: Preset, done: &Completion) {
    tracing::debug!(
        provider = preset.id(),
        input_tokens = done.usage.input_tokens,
        output_tokens = done.usage.output_tokens,
        cache_read_input_tokens = done.usage.cache_read_input_tokens,
        cache_creation_input_tokens = done.usage.cache_creation_input_tokens,
        "assistant usage"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_reads_seconds_and_dates() {
        let headers = |value: &str| HeaderMap::from_iter([(reqwest::header::RETRY_AFTER, HeaderValue::from_str(value).unwrap())]);
        assert_eq!(retry_after(&headers("7")), Some(7));
        assert_eq!(retry_after(&headers("0.4")), Some(1));
        assert_eq!(retry_after(&headers("Wed, 21 Oct 2015 07:28:00 GMT")), Some(0));
        assert_eq!(retry_after(&headers("soon")), None);
        assert_eq!(retry_after(&headers("-3")), None);
        assert_eq!(retry_after(&HeaderMap::new()), None);
    }

    #[test]
    fn a_key_never_shows_up_in_debug_output() {
        let client = Client::new(Preset::OpenAi, None, Some("sk-fixture-secret")).unwrap();
        assert!(!format!("{client:?}").contains("secret"));
        assert!(!format!("{:?}", client.key).contains("secret"));
    }

    #[test]
    fn providers_that_need_a_key_or_an_address_say_so_before_sending() {
        assert_eq!(Client::new(Preset::OpenAi, None, None).unwrap_err(), AssistantError::Unauthorized);
        assert_eq!(Client::new(Preset::OpenAi, None, Some("  ")).unwrap_err(), AssistantError::Unauthorized);
        assert_eq!(Client::new(Preset::Custom, None, None).unwrap_err(), AssistantError::InvalidEndpoint);
        assert!(Client::new(Preset::Ollama, None, None).is_ok());
    }

    #[test]
    fn requests_go_to_each_providers_own_address() {
        let at = |preset, wire| Client::new(preset, None, Some("fixture-key")).unwrap().url(Preset::chat_path(preset, wire));
        assert_eq!(at(Preset::Anthropic, Wire::Messages), "https://api.anthropic.com/v1/messages");
        assert_eq!(at(Preset::OpenAi, Wire::Responses), "https://api.openai.com/v1/responses");
        assert_eq!(at(Preset::OpenCode, Wire::Messages), "https://opencode.ai/inference/anthropic/v1/messages");
        assert_eq!(at(Preset::OpenCode, Wire::Responses), "https://opencode.ai/inference/openai/v1/responses");
        assert_eq!(at(Preset::OpenCode, Wire::ChatCompletions), "https://opencode.ai/inference/openai/v1/chat/completions");
        assert_eq!(at(Preset::Ollama, Wire::ChatCompletions), "http://localhost:11434/v1/chat/completions");
        assert_eq!(at(Preset::OllamaCloud, Wire::ChatCompletions), "https://ollama.com/v1/chat/completions");
        assert_eq!(at(Preset::Gemini, Wire::ChatCompletions), "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions");
        assert_eq!(at(Preset::OpenRouter, Wire::ChatCompletions), "https://openrouter.ai/api/v1/chat/completions");
    }

    #[test]
    fn a_new_model_or_new_instructions_change_the_fingerprint() {
        let client = Client::new(Preset::OpenCode, None, Some("fixture-key")).unwrap();
        let base = client.fingerprint("gpt-6.2-sol", "system");
        assert_eq!(base, client.clone().with_session("other").fingerprint("gpt-6.2-sol", "system"));
        assert_ne!(base, client.fingerprint("gpt-6.3-astra", "system"));
        assert_ne!(base, client.fingerprint("gpt-6.2-sol", "other system"));
        assert_ne!(base, client.clone().with_wire(Wire::Responses).fingerprint("gpt-6.2-sol", "system"));
    }
}
