//! Ask Hearth uses one local model. The app owns consent and session state.
//! This crate has no game registry, filesystem, credentials or deployment tools.

mod setup;
pub use setup::{Advice, Decision, SetupInput};

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

pub const MODEL: &str = "qwen3.5:2b";
// Pin the local manifest for this experiment. A tag alone could point at a
// different model (including a remote alias) between benchmark runs.
pub const DIGEST: &str = "0689d44085e06d165161a8a9a1731344278cfb5aade63a3c3dbdb48ab54b130a";
const MAX_INPUT: usize = 12_000;
const MAX_REPLY_BYTES: usize = 128 * 1024;
const CHAT: &str = "\
You are Ask Hearth, a read-only helper inside Hearth Mod Manager. \
Answer modding questions briefly in plain language. You can only see this chat. \
You cannot inspect files, use the internet, install mods or make changes. \
Never claim you did. Ask for missing details instead of inventing them. \
Never request credentials, account data, personal paths or logs. \
Never recommend running unknown code, bypassing anti-cheat, or manually deleting or replacing game files. \
Hearth stages mods separately. Deploy puts enabled files into the game, tracks them and backs up originals. \
Purge removes deployed files and restores backups. Profiles have separate enabled mods and priorities. \
Higher mod priority wins file conflicts. Bethesda plugin load order is separate from mod priority. \
For unfamiliar games, Check a setup can suggest a folder from relative paths, but cannot add support.";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Start Ollama on this computer and try again.")]
    Offline,
    #[error(
        "Ask Hearth needs the tested local model. Run ollama pull qwen3.5:2b and check the model version."
    )]
    Model,
    #[error(
        "Ollama couldn't complete the request. Shorten the text or restart Ollama and try again."
    )]
    Request,
    #[error("The model gave an incomplete answer. Try again with a shorter question or listing.")]
    Invalid,
    #[error("Enter a question and keep the last 12 messages under 12,000 characters in total.")]
    ChatInput,
    #[error(
        "Enter the game and archive listings. Keep at most 64 game folders and 12,000 characters in total."
    )]
    SetupInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

pub struct LocalModel {
    http: Client,
    base: String,
}

impl LocalModel {
    pub async fn connect() -> Result<Self, Error> {
        Self::on_port(11434).await
    }

    /// The baseline and optional desktop experiment use their own offline
    /// instance so neither sends prompts to the player's Ollama server.
    pub async fn experiment() -> Result<Self, Error> {
        Self::on_port(11439).await
    }

    async fn on_port(port: u16) -> Result<Self, Error> {
        let model = Self {
            http: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(90))
                .build()
                .map_err(|_| Error::Offline)?,
            base: format!("http://127.0.0.1:{port}/api"),
        };
        let tags = send(model.http.get(format!("{}/tags", model.base))).await?;
        let entry = tags["models"]
            .as_array()
            .and_then(|models| models.iter().find(|entry| entry["name"] == MODEL));
        if !entry.is_some_and(|e| {
            e["digest"] == DIGEST && e["remote_host"].is_null() && e["remote_model"].is_null()
        }) {
            return Err(Error::Model);
        }
        Ok(model)
    }

    pub async fn chat(&self, messages: &[Message]) -> Result<String, Error> {
        if messages.len() > 12
            || messages.last().is_none_or(|m| m.role != Role::User)
            || messages.iter().any(|m| m.content.trim().is_empty())
            || messages
                .iter()
                .map(|m| m.content.chars().count())
                .sum::<usize>()
                > MAX_INPUT
        {
            return Err(Error::ChatInput);
        }
        let mut conversation = vec![json!({"role": "system", "content": CHAT})];
        conversation.extend(messages.iter().map(|m| json!(m)));
        self.complete(conversation, None).await
    }

    /// Returns the model's original decision for the benchmark. The desktop
    /// always calls Advice::checked before displaying a folder.
    pub async fn setup(&self, input: &SetupInput) -> Result<Advice, Error> {
        let (messages, schema) = input.request()?;
        let content = self.complete(messages, Some(schema)).await?;
        Advice::parse(&content)
    }

    async fn complete(&self, messages: Vec<Value>, format: Option<Value>) -> Result<String, Error> {
        let mut body = json!({
            "model": MODEL, "messages": messages, "think": false, "stream": false,
            "keep_alive": "2m",
            "options": {
                "temperature": 0, "seed": 42, "num_ctx": 16384,
                "num_predict": if format.is_some() { 256 } else { 768 }
            }
        });
        if let Some(schema) = format {
            body["format"] = schema;
        }
        let reply = send(self.http.post(format!("{}/chat", self.base)).json(&body)).await?;
        if reply["done"] != true
            || reply["done_reason"] != "stop"
            || reply["message"]["role"] != "assistant"
        {
            return Err(Error::Invalid);
        }
        reply["message"]["content"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .ok_or(Error::Invalid)
    }
}

// Never include upstream response text, request content or URLs in errors.
// Even a service on loopback can be misconfigured or return unbounded data.
async fn send(request: reqwest::RequestBuilder) -> Result<Value, Error> {
    let mut response = request.send().await.map_err(|e| {
        if e.is_connect() {
            Error::Offline
        } else {
            Error::Request
        }
    })?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Error::Model);
    }
    if !response.status().is_success() {
        return Err(Error::Request);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Request)? {
        if chunk.len() > MAX_REPLY_BYTES - bytes.len() {
            return Err(Error::Invalid);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests;
