//! Turns each provider's model list into choices a player can make.

use crate::preset::{Preset, Wire};
use crate::AssistantError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    /// A few words on what it's like or what it costs. Can be empty.
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub recommended: bool,
    pub wire: Wire,
}

impl ModelOption {
    fn new(preset: Preset, id: &str) -> Self {
        Self {
            id: id.into(),
            name: id.into(),
            hint: String::new(),
            recommended: false,
            wire: preset.wire_for(id),
        }
    }

    /// A model the player typed in, or one saved by an older version.
    pub fn typed(preset: Preset, id: &str) -> Self {
        picks(preset)
            .iter()
            .position(|pick| pick.0 == id)
            .map_or_else(|| Self::new(preset, id), |index| picked(preset, index))
    }
}

/// Id, name, and what sets it apart. The first one is what Hearth suggests.
type Pick = (&'static str, &'static str, &'static str);

const CLAUDE: &[Pick] = &[
    ("claude-opus-5-6", "Claude Opus 5.6", "Best at working things out"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6", "Faster, half the price of Opus"),
    ("claude-haiku-5-5", "Claude Haiku 5.5", "Fastest and cheapest"),
    ("claude-fable-5-2", "Claude Fable 5.2", "Most capable, twice the price of Opus"),
];
const OPENAI: &[Pick] = &[
    ("gpt-6.2-sol", "GPT-6.2 Sol", "Good at most things for the price"),
    ("gpt-6.3-astra", "GPT-6.3 Astra", "Most capable, costs more"),
    ("gpt-6.1-terra", "GPT-6.1 Terra", "Fast"),
    ("gpt-6-luna", "GPT-6 Luna", "Cheapest"),
];
const OPENCODE: &[Pick] = &[
    ("claude-opus-5-6", "Claude Opus 5.6", "Medium cost"),
    ("gpt-6.2-sol", "GPT-6.2 Sol", "Medium cost"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6", "Medium cost"),
    ("glm-5.3", "GLM-5.3", "Low cost"),
];
const GEMINI: &[Pick] = &[("gemini-helium", "Gemini Helium", "")];

fn picks(preset: Preset) -> &'static [Pick] {
    match preset {
        Preset::Anthropic => CLAUDE,
        Preset::OpenAi => OPENAI,
        Preset::OpenCode => OPENCODE,
        Preset::Gemini => GEMINI,
        // These depend on what the player installed, or change too often.
        Preset::Ollama | Preset::OllamaCloud | Preset::OpenRouter | Preset::LmStudio | Preset::Custom => &[],
    }
}

fn picked(preset: Preset, index: usize) -> ModelOption {
    let (id, name, hint) = picks(preset)[index];
    ModelOption {
        name: name.into(),
        hint: hint.into(),
        recommended: index == 0,
        ..ModelOption::new(preset, id)
    }
}

/// Choices to show before a provider's own list has loaded.
pub fn suggested_models(preset: Preset) -> Vec<ModelOption> {
    (0..picks(preset).len()).map(|index| picked(preset, index)).collect()
}

/// Reads a provider's list, leaves out models Hearth can't use, and puts the
/// ones worth trying first.
pub(crate) fn parse_models(preset: Preset, list: &Value) -> Result<Vec<ModelOption>, AssistantError> {
    let key = if preset == Preset::OllamaCloud { "models" } else { "data" };
    let items = match &list[key] {
        Value::Array(items) => items.as_slice(),
        // Ollama says null when nothing is downloaded.
        Value::Null if preset.local() => &[],
        _ => return Err(AssistantError::Incomplete),
    };
    let mut models: Vec<ModelOption> = Vec::new();
    for item in items {
        if let Some(model) = read_model(preset, item)
            && !models.iter().any(|known| known.id == model.id)
        {
            models.push(model);
        }
    }
    if preset == Preset::OpenAi {
        let released = |id: &str| items.iter().find(|item| item["id"] == id).and_then(|item| item["created"].as_u64());
        models.sort_by_key(|model| std::cmp::Reverse(released(&model.id)));
    }
    if preset == Preset::OpenRouter {
        models.sort_by_key(|model| model.name.to_lowercase());
    }
    let picks = picks(preset);
    let rank = |model: &ModelOption| picks.iter().position(|pick| pick.0 == model.id).unwrap_or(picks.len());
    models.sort_by_key(rank);
    // Only a model Hearth knows gets suggested, and only the best one there.
    if let Some(first) = models.first_mut() {
        first.recommended = rank(first) < picks.len();
    }
    Ok(models)
}

fn read_model(preset: Preset, item: &Value) -> Option<ModelOption> {
    let id = item["id"].as_str().or_else(|| item["name"].as_str())?.trim();
    let id = if preset == Preset::Gemini { id.trim_start_matches("models/") } else { id };
    if id.is_empty() || !usable(preset, id, item) {
        return None;
    }
    let mut model = ModelOption::new(preset, id);
    if let Some(pick) = picks(preset).iter().find(|pick| pick.0 == id) {
        model.name = pick.1.into();
        model.hint = pick.2.into();
    } else if let Some(name) = item["display_name"].as_str().or_else(|| item["name"].as_str()) {
        model.name = name.trim_start_matches("models/").into();
    } else if matches!(preset, Preset::OpenAi | Preset::Gemini) {
        model.name = pretty_name(id);
    }
    match preset {
        Preset::OpenCode => {
            if let Some(price) = item["cost"]["text"]["output"]["price"].as_f64() {
                model.hint = cost_hint(price).into();
            }
            model.wire = opencode_wire(item).unwrap_or(model.wire);
        }
        Preset::OpenRouter => {
            let per_token = item["pricing"]["completion"].as_str().and_then(|price| price.parse::<f64>().ok());
            model.hint = per_token.map(|price| cost_hint(price * 1_000_000.0)).unwrap_or_default().into();
        }
        Preset::Ollama => {
            let cloud = id.ends_with("cloud") && id.contains(':');
            model.hint = if cloud { "Runs in Ollama's cloud" } else { "Runs on this PC" }.into();
        }
        _ => {}
    }
    Some(model)
}

fn usable(preset: Preset, id: &str, item: &Value) -> bool {
    let has = |words: &[&str]| words.iter().any(|word| id.contains(word));
    match preset {
        Preset::Anthropic => item["lifecycle"] != "retired",
        Preset::OpenAi => {
            let reasoning = id.strip_prefix('o').is_some_and(|rest| rest.starts_with(|digit: char| digit.is_ascii_digit()));
            (id.starts_with("gpt-") || reasoning) && !has(NOT_FOR_CHAT) && !has(&["oss", "cyber", "rosalind", "chat-latest"]) && !dated(id)
        }
        Preset::OpenCode => {
            // Free models only answer OpenCode's own app.
            let free = item["cost"]["text"]["output"]["price"].as_f64() == Some(0.0) || id.ends_with("-free");
            item["type"].as_str().is_none_or(|kind| kind == "chat")
                && item["capabilities"]["tools"]["supported"].as_bool().unwrap_or(true)
                && !free
        }
        Preset::Gemini => id.starts_with("gemini-") && !has(NOT_FOR_CHAT),
        Preset::OllamaCloud => !has(&["embed"]) && lists(&item["capabilities"], "tools"),
        Preset::Ollama | Preset::LmStudio | Preset::Custom => !has(&["embed"]),
        // Asked to list only models that use tools, but that includes some
        // that only take work in bulk.
        Preset::OpenRouter => lists(&item["endpoints"], "/api/v1/chat/completions"),
    }
}

/// Whether `list` names `wanted`. A service that doesn't say gets the benefit
/// of the doubt.
fn lists(list: &Value, wanted: &str) -> bool {
    list.as_array().is_none_or(|names| names.iter().any(|name| name == wanted))
}

const NOT_FOR_CHAT: &[&str] = &[
    "audio", "computer-use", "decision", "embed", "image", "instruct", "live", "moderation", "realtime", "robotics", "search",
    "transcribe", "translate", "tts", "whisper",
];

/// `gpt-6.2-sol-2026-11-17` is the same model as `gpt-6.2-sol`.
fn dated(id: &str) -> bool {
    let tail: Vec<&str> = id.rsplitn(4, '-').take(3).collect();
    tail.len() == 3
        && tail.iter().rev().zip([4, 2, 2]).all(|(part, length)| part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn opencode_wire(item: &Value) -> Option<Wire> {
    let native = |name: &str| match name {
        "messages" => Some(Wire::Messages),
        "responses" => Some(Wire::Responses),
        "chat-completions" => Some(Wire::ChatCompletions),
        // Gemini's own format. OpenCode translates Chat Completions for it.
        "generate-content" | "interactions" => Some(Wire::ChatCompletions),
        _ => None,
    };
    item["recommended_api"].as_str().and_then(native).or_else(|| {
        let formats = item["api"].as_object()?;
        formats.keys().find_map(|name| native(name))
    })
}

/// Words instead of prices per million tokens, which mean little to players.
fn cost_hint(output_price: f64) -> &'static str {
    match output_price {
        // OpenRouter's way of saying the price depends on the model it picks.
        price if price < 0.0 => "",
        0.0 => "Free, with limits",
        price if price <= 1.0 => "Very low cost",
        price if price <= 6.0 => "Low cost",
        price if price <= 20.0 => "Medium cost",
        _ => "High cost",
    }
}

/// `gpt-6.2-sol` reads better as `GPT-6.2 Sol`.
fn pretty_name(id: &str) -> String {
    let mut words = id.split('-').map(|word| {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect::<String>())
    });
    match words.next().as_deref() {
        Some("Gpt") => format!("GPT-{}", words.collect::<Vec<_>>().join(" ")),
        Some("Gemini") => format!("Gemini {}", words.collect::<Vec<_>>().join(" ")),
        _ => id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(models: &[ModelOption]) -> Vec<&str> {
        models.iter().map(|model| model.id.as_str()).collect()
    }

    fn data(ids: &[&str]) -> Value {
        json!({ "data": ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>() })
    }

    #[test]
    fn suggestions_put_one_model_forward() {
        for preset in Preset::ALL {
            let models = suggested_models(preset);
            assert_eq!(models.iter().filter(|model| model.recommended).count(), usize::from(!models.is_empty()));
            assert!(models.first().is_none_or(|first| first.recommended));
        }
        assert_eq!(suggested_models(Preset::Anthropic)[0].id, "claude-opus-5-6");
        assert_eq!(suggested_models(Preset::OpenAi)[0].wire, Wire::Responses);
    }

    #[test]
    fn claude_keeps_its_own_names_and_drops_retired_models() {
        let list = json!({ "data": [
            { "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5", "lifecycle": "active" },
            { "id": "claude-opus-3", "display_name": "Claude Opus 3", "lifecycle": "retired" },
            { "id": "claude-opus-5-6", "display_name": "Claude Opus 5.6", "lifecycle": "active" },
        ] });
        let models = parse_models(Preset::Anthropic, &list).unwrap();
        assert_eq!(ids(&models), ["claude-opus-5-6", "claude-opus-5-5"]);
        assert!(models[0].recommended && !models[1].recommended);
        assert_eq!(models[1].name, "Claude Opus 5.5");
    }

    #[test]
    fn openai_lists_only_models_that_can_chat_and_newest_first() {
        let list = json!({ "data": [
            { "id": "gpt-5.4-mini", "created": 10 },
            { "id": "gpt-6.2-sol-2026-11-17", "created": 60 },
            { "id": "gpt-6.2-sol", "created": 60 },
            { "id": "gpt-6.1-sol", "created": 50 },
            { "id": "gpt-6-luna", "created": 40 },
            { "id": "gpt-6-luna-decision", "created": 40 },
            { "id": "gpt-realtime-2.1", "created": 90 },
            { "id": "gpt-image-2.6-flare", "created": 90 },
            { "id": "gpt-6.2-cyber", "created": 90 },
            { "id": "gpt-oss-120b", "created": 1 },
            { "id": "text-embedding-3-small", "created": 1 },
            { "id": "omni-moderation-latest", "created": 1 },
            { "id": "o3", "created": 5 },
        ] });
        let models = parse_models(Preset::OpenAi, &list).unwrap();
        assert_eq!(ids(&models), ["gpt-6.2-sol", "gpt-6-luna", "gpt-6.1-sol", "gpt-5.4-mini", "o3"]);
        assert_eq!(models[2].name, "GPT-6.1 Sol");
        assert_eq!(models[4].name, "o3");
        assert!(models.iter().all(|model| model.wire == Wire::Responses));
    }

    #[test]
    fn opencode_models_use_their_own_format_and_free_ones_are_hidden() {
        let model = |id: &str, kind: &str, tools: bool, price: f64, api: &str| {
            json!({ "id": id, "name": id.to_uppercase(), "type": kind, "recommended_api": api,
                "capabilities": { "tools": { "supported": tools } }, "cost": { "text": { "output": { "price": price } } } })
        };
        let list = json!({ "data": [
            model("kimi-k3.1-pro", "chat", true, 10.0, "chat-completions"),
            model("qwen3.8-flash", "chat", true, 0.47, "messages"),
            model("grok-4.7", "chat", true, 6.0, "responses"),
            model("gemini-helium", "chat", true, 7.5, "generate-content"),
            model("gpt-6.3-astra", "chat", true, 40.0, "responses"),
            model("gpt-6.2-sol", "chat", true, 10.0, "responses"),
            model("big-pickle", "chat", true, 0.0, "chat-completions"),
            model("no-tools", "chat", false, 1.0, "chat-completions"),
            model("gpt-transcribe", "transcription", true, 1.0, "responses"),
            // Only OpenAI's fields arrive when OpenCode's own data is down.
            { "id": "claude-opus-5-6" },
        ] });
        let models = parse_models(Preset::OpenCode, &list).unwrap();
        assert_eq!(
            ids(&models),
            ["claude-opus-5-6", "gpt-6.2-sol", "kimi-k3.1-pro", "qwen3.8-flash", "grok-4.7", "gemini-helium", "gpt-6.3-astra"]
        );
        let wire = |id: &str| models.iter().find(|model| model.id == id).unwrap().wire;
        assert_eq!(wire("claude-opus-5-6"), Wire::Messages);
        assert_eq!(wire("qwen3.8-flash"), Wire::Messages);
        assert_eq!(wire("grok-4.7"), Wire::Responses);
        assert_eq!(wire("gemini-helium"), Wire::ChatCompletions);
        let hint = |id: &str| models.iter().find(|model| model.id == id).unwrap().hint.clone();
        assert_eq!(hint("qwen3.8-flash"), "Very low cost");
        assert_eq!(hint("gpt-6.3-astra"), "High cost");
    }

    #[test]
    fn ollama_says_which_models_leave_this_pc() {
        let models = parse_models(Preset::Ollama, &data(&["qwen3.5:9b", "gpt-oss:120b-cloud", "gemma4:cloud", "nomic-embed-text"])).unwrap();
        assert_eq!(ids(&models), ["qwen3.5:9b", "gpt-oss:120b-cloud", "gemma4:cloud"]);
        assert_eq!(models[0].hint, "Runs on this PC");
        assert_eq!(models[1].hint, "Runs in Ollama's cloud");
        assert_eq!(models[2].hint, "Runs in Ollama's cloud");
        assert!(models.iter().all(|model| !model.recommended));
        assert_eq!(parse_models(Preset::Ollama, &json!({ "object": "list", "data": null })).unwrap(), []);
        let cloud = parse_models(
            Preset::OllamaCloud,
            &json!({ "models": [
                { "name": "gemma4:31b", "model": "gemma4:31b" },
                { "name": "clef:27b", "model": "clef:27b", "capabilities": ["decision", "vision"] },
                { "name": "glm-5.4", "model": "glm-5.4", "capabilities": ["completion", "thinking", "tools"] },
            ] }),
        )
        .unwrap();
        assert_eq!(ids(&cloud), ["gemma4:31b", "glm-5.4"], "a model that can't use tools can't use Hearth's");
    }

    #[test]
    fn other_lists_are_cleaned_up_too() {
        let gemini = parse_models(
            Preset::Gemini,
            &data(&["models/gemini-4-neon", "models/gemini-helium", "models/gemini-embedding-2", "models/gemini-4-live", "models/veo-3"]),
        )
        .unwrap();
        assert_eq!(ids(&gemini), ["gemini-helium", "gemini-4-neon"]);
        assert_eq!(gemini[1].name, "Gemini 4 Neon");
        let router = json!({ "data": [
            { "id": "z/model", "name": "Zed", "pricing": { "completion": "0.000015" } },
            { "id": "a/model:free", "name": "alpha", "pricing": { "completion": "0" }, "endpoints": ["/api/v1/chat/completions", "/api/v1/messages"] },
            // Half price, but only for work that's handed in to be done later.
            { "id": "a/model:batch", "name": "alpha (batch)", "pricing": { "completion": "0.000005" }, "endpoints": ["/api/v1/batches"] },
            // Costs whatever the model it picks costs.
            { "id": "openrouter/auto", "name": "Auto Router", "pricing": { "completion": "-1" } },
        ] });
        let router = parse_models(Preset::OpenRouter, &router).unwrap();
        assert_eq!(ids(&router), ["a/model:free", "openrouter/auto", "z/model"]);
        assert_eq!(router[0].hint, "Free, with limits");
        assert_eq!(router[1].hint, "");
        assert_eq!(router[2].hint, "Medium cost");
        assert_eq!(parse_models(Preset::Custom, &json!({ "nope": [] })), Err(AssistantError::Incomplete));
    }

    #[test]
    fn a_typed_model_keeps_what_hearth_knows_about_it() {
        let known = ModelOption::typed(Preset::Anthropic, "claude-sonnet-5-6");
        assert_eq!(known.name, "Claude Sonnet 5.6");
        assert!(!known.recommended);
        let unknown = ModelOption::typed(Preset::OpenCode, "claude-next");
        assert_eq!((unknown.name.as_str(), unknown.wire), ("claude-next", Wire::Messages));
    }

    #[test]
    fn dates_are_recognized_only_at_the_end() {
        assert!(dated("gpt-6.2-sol-2026-11-17"));
        assert!(!dated("gpt-6.2-sol"));
        assert!(!dated("gpt-5.4-mini"));
        assert!(!dated("o3"));
    }
}
