//! Which AI service answers, with which key and model. Keys stay in the
//! system's credential store; everything else is a setting.

use super::AssistantGate;
use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use crate::nexus::CREDENTIAL_STORE;
use hearth_assistant::{AssistantError, Client, ModelOption, Preset, compatible_base, suggested_models};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::State;

/// Not the name Hearth 0.2.13 used, so a service chosen back then doesn't
/// turn this on without the player asking for it.
const KEY: &str = "assistant.connection";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Connection {
    provider: Option<Preset>,
    /// The address of the player's own server.
    custom_base: String,
    /// The model chosen for each service.
    models: HashMap<Preset, ModelOption>,
}

impl Connection {
    /// Settings that can't be read leave Ask Hearth off.
    fn load(ctx: &AppCtx) -> Self {
        ctx.store().get_setting(KEY).ok().flatten().unwrap_or_default()
    }

    fn save(&self, ctx: &AppCtx) -> CmdResult<()> {
        Ok(ctx.store().set_setting(KEY, self)?)
    }

    /// Switches to a service that just answered. `listed` is what it offers.
    fn connected(mut self, provider: Preset, base: String, listed: &[ModelOption]) -> Self {
        self.provider = Some(provider);
        if provider == Preset::Custom && base != self.custom_base {
            self.custom_base = base;
            self.models.remove(&provider);
        }
        let chosen = self.models.get(&provider).map(|model| model.id.clone());
        let listed_now = chosen.and_then(|id| listed.iter().find(|model| model.id == id));
        if let Some(model) = listed_now {
            self.models.insert(provider, model.clone());
        } else if provider.local() {
            // The app on this PC knows exactly which models it has.
            self.models.remove(&provider);
        }
        if !self.models.contains_key(&provider)
            && let Some(model) = automatic(listed)
        {
            self.models.insert(provider, model.clone());
        }
        self
    }

    fn forget(&mut self, provider: Preset) {
        self.models.remove(&provider);
        if provider == Preset::Custom {
            self.custom_base.clear();
        }
        if self.provider == Some(provider) {
            self.provider = None;
        }
    }

    fn status(self, saved: Vec<Preset>) -> AssistantStatus {
        let model = self.provider.and_then(|provider| self.models.get(&provider).cloned());
        let complete = self.provider.is_some_and(|provider| {
            (!provider.requires_key() || saved.contains(&provider)) && (provider != Preset::Custom || !self.custom_base.is_empty())
        });
        AssistantStatus { ready: complete && model.is_some(), provider: self.provider, model, custom_base: self.custom_base, saved }
    }
}

/// The model to start with, when there's an obvious one.
fn automatic(models: &[ModelOption]) -> Option<&ModelOption> {
    models.iter().find(|model| model.recommended).or(if let [only] = models { Some(only) } else { None })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantStatus {
    provider: Option<Preset>,
    model: Option<ModelOption>,
    custom_base: String,
    /// Services with a key saved on this PC.
    saved: Vec<Preset>,
    ready: bool,
}

#[derive(Debug, Serialize)]
pub struct AssistantConnection {
    status: AssistantStatus,
    models: Vec<ModelOption>,
    /// Why Hearth couldn't check everything, when the key was kept anyway.
    note: Option<String>,
}

// ---- keys ------------------------------------------------------------------

fn entry(provider: Preset) -> keyring::Result<keyring::Entry> {
    crate::nexus::credential_entry(&format!("{}-api-key", provider.id()))
}

fn saved_key(provider: Preset) -> Option<String> {
    if provider.local() {
        return None;
    }
    entry(provider).and_then(|entry| entry.get_password()).ok().filter(|key| !key.trim().is_empty())
}

/// Every saved key, so that none can end up in a chat or a problem report.
pub(crate) fn saved_keys() -> impl Iterator<Item = String> {
    Preset::ALL.into_iter().filter_map(saved_key)
}

fn save_key(provider: Preset, key: &str) -> CmdResult<()> {
    entry(provider).and_then(|entry| entry.set_password(key)).map_err(|error| {
        tracing::warn!(service = provider.id(), %error, "couldn't save an API key");
        CmdError::user(format!("Firefellow couldn't save the key in {CREDENTIAL_STORE}. Try again, or restart your PC first."))
    })
}

fn remove_key(provider: Preset) -> CmdResult<()> {
    if provider.local() {
        return Ok(());
    }
    match entry(provider).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => {
            tracing::warn!(service = provider.id(), %error, "couldn't remove an API key");
            Err(CmdError::user(format!(
                "Firefellow couldn't remove the key from {CREDENTIAL_STORE}. Remove the Hearth entry for \"{}-api-key\" there by hand.",
                provider.id()
            )))
        }
    }
}

/// The key the player typed or copied. `None` when they gave none.
fn entered_key(provider: Preset, typed: &str, copied: Option<String>) -> CmdResult<Option<String>> {
    if provider.local() {
        return Ok(None);
    }
    let key = match copied {
        Some(copied) if copied.trim().is_empty() => {
            return Err(CmdError::user("The clipboard is empty. Copy your key first, then try again."));
        }
        Some(copied) => copied,
        None => typed.to_owned(),
    };
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    provider.check_key(key).map_err(|problem| CmdError::user(problem.user_message(provider)))?;
    Ok(Some(key.to_owned()))
}

/// Read only when the player pressed the button that says so.
fn clipboard() -> String {
    crate::fixture::clipboard_text()
        .unwrap_or_else(|| arboard::Clipboard::new().and_then(|mut board| board.get_text()).ok())
        .unwrap_or_default()
}

// ---- talking to a service --------------------------------------------------

/// The service that answers right now, ready to use.
pub(super) struct Service {
    pub preset: Preset,
    pub model: ModelOption,
    pub client: Client,
    /// The chat never leaves this PC.
    pub on_this_pc: bool,
}

pub(super) async fn service(ctx: &Ctx, session: &str) -> CmdResult<Service> {
    let connection = Connection::load(ctx);
    let preset = connection.provider.ok_or_else(|| CmdError::user("Choose a service for Ask Firefellow first."))?;
    let model = connection.models.get(&preset).cloned().ok_or_else(|| CmdError::user("Choose a model for Ask Firefellow first."))?;
    let key = blocking(move || Ok(saved_key(preset))).await?;
    if key.is_none() && preset.requires_key() {
        return Err(CmdError::user(format!("Firefellow has no {} key any more. Add one in Ask Firefellow's settings.", preset.label())));
    }
    let client = client(preset, &connection.custom_base, key.as_deref())?.with_wire(model.wire).with_session(session);
    Ok(Service { on_this_pc: runs_here(preset, &connection.custom_base, &model.id), preset, model, client })
}

/// Whether what's sent stays on this PC. Ollama can also pass a chat on to
/// its own cloud, for models with names like `gpt-oss:120b-cloud`.
fn runs_here(preset: Preset, custom_base: &str, model: &str) -> bool {
    match preset {
        Preset::Custom => is_loopback(custom_base),
        Preset::Ollama => !model.rsplit_once(':').is_some_and(|(_, tag)| tag.ends_with("cloud")),
        preset => preset.local(),
    }
}

fn is_loopback(base: &str) -> bool {
    compatible_base(base).is_ok_and(|url| match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    })
}

fn client(preset: Preset, custom_base: &str, key: Option<&str>) -> CmdResult<Client> {
    let base = match crate::fixture::dir() {
        Some(_) => test_base(preset, custom_base, std::env::var("HEARTH_ASSISTANT_API_BASE").ok()).map(Some),
        None => Ok((preset == Preset::Custom).then(|| custom_base.to_owned())),
    };
    base.and_then(|base| Client::new(preset, base.as_deref(), key)).map_err(|error| CmdError::user(error.user_message(preset)))
}

/// Under the desktop tests every request goes to a server on this PC, or
/// nowhere. `server` stands in for each service under its own name.
fn test_base(preset: Preset, custom_base: &str, server: Option<String>) -> Result<String, AssistantError> {
    let on_this_pc = |base: String| is_loopback(&base).then_some(base).ok_or(AssistantError::Network);
    let Some(real) = preset.base() else {
        return on_this_pc(custom_base.to_owned());
    };
    let server = on_this_pc(server.unwrap_or_default())?;
    let real = url::Url::parse(real).map_err(|_| AssistantError::InvalidEndpoint)?;
    Ok(format!("{}/{}{}", server.trim_end_matches('/'), preset.id(), real.path().trim_end_matches('/')))
}

/// What a service offers this key, and what to tell the player when Hearth
/// couldn't find out.
async fn look_up(client: &Client, provider: Preset) -> CmdResult<(Vec<ModelOption>, Option<String>)> {
    let listed = async {
        client.check_key().await?;
        client.models().await
    };
    let error = match listed.await {
        Ok(models) => return Ok((models, None)),
        Err(error) => error,
    };
    // Nothing works with the wrong key or address. Other trouble passes, so a
    // key isn't refused because a service is busy or the PC is offline.
    let certain = matches!(error, AssistantError::Unauthorized | AssistantError::InvalidEndpoint | AssistantError::KeyNeedsWorkspace);
    if certain || provider.local() || provider == Preset::Custom {
        return Err(CmdError::user(error.user_message(provider)));
    }
    let note = match error {
        AssistantError::NoAccess => {
            format!("This key isn't allowed to list {}'s models. You can still pick one of these.", provider.label())
        }
        error => format!("{} The key is saved, but Firefellow couldn't check it yet.", error.user_message(provider)),
    };
    Ok((suggested_models(provider), Some(note)))
}

// ---- commands --------------------------------------------------------------

async fn status(ctx: &Ctx) -> CmdResult<AssistantStatus> {
    let ctx = ctx.clone();
    blocking(move || {
        let saved = Preset::ALL.into_iter().filter(|provider| saved_key(*provider).is_some()).collect();
        Ok(Connection::load(&ctx).status(saved))
    })
    .await
}

#[tauri::command]
pub async fn assistant_status(ctx: State<'_, Ctx>) -> CmdResult<AssistantStatus> {
    status(&ctx).await
}

#[tauri::command]
pub async fn assistant_connect(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    provider: Preset,
    key: String,
    clipboard: bool,
    base: String,
) -> CmdResult<AssistantConnection> {
    let _busy = gate.begin()?;
    let ctx = ctx.inner().clone();
    let current = Connection::load(&ctx);
    let base = if provider == Preset::Custom {
        let url = compatible_base(base.trim()).map_err(|error| CmdError::user(error.user_message(provider)))?;
        url.as_str().trim_end_matches('/').to_owned()
    } else {
        String::new()
    };
    // A key for one server never goes to another.
    let same_server = provider != Preset::Custom || base == current.custom_base;
    let (entered, saved) = blocking(move || {
        let copied = clipboard.then(self::clipboard);
        let entered = entered_key(provider, &key, copied)?;
        let saved = if entered.is_none() && same_server { saved_key(provider) } else { None };
        Ok((entered, saved))
    })
    .await?;
    let key = entered.as_deref().or(saved.as_deref());
    if key.is_none() && provider.requires_key() {
        return Err(CmdError::user(format!("Paste your {} API key first.", provider.label())));
    }
    let (models, note) = look_up(&client(provider, &base, key)?, provider).await?;

    blocking(move || match entered {
        Some(key) => save_key(provider, &key),
        None if !same_server => remove_key(provider),
        None => Ok(()),
    })
    .await?;
    current.connected(provider, base, &models).save(&ctx)?;
    tracing::info!(service = provider.id(), models = models.len(), "Ask Hearth connected");
    if note.is_none() {
        lock(&gate.lists).insert(provider, models.clone());
    }
    Ok(AssistantConnection { status: status(&ctx).await?, models, note })
}

#[tauri::command]
pub async fn assistant_disconnect(ctx: State<'_, Ctx>, gate: State<'_, AssistantGate>, provider: Preset) -> CmdResult<AssistantStatus> {
    let _busy = gate.begin()?;
    blocking(move || remove_key(provider)).await?;
    let mut connection = Connection::load(&ctx);
    connection.forget(provider);
    connection.save(&ctx)?;
    lock(&gate.lists).remove(&provider);
    status(&ctx).await
}

#[tauri::command]
pub async fn assistant_models(ctx: State<'_, Ctx>, gate: State<'_, AssistantGate>, provider: Preset) -> CmdResult<Vec<ModelOption>> {
    let key = blocking(move || Ok(saved_key(provider))).await?;
    let client = client(provider, &Connection::load(&ctx).custom_base, key.as_deref())?;
    let models = match client.models().await {
        Ok(models) => models,
        // Some keys may use models without being allowed to list them.
        Err(AssistantError::NoAccess) if !suggested_models(provider).is_empty() => return Ok(suggested_models(provider)),
        Err(error) => return Err(CmdError::user(error.user_message(provider))),
    };
    lock(&gate.lists).insert(provider, models.clone());
    Ok(models)
}

#[tauri::command]
pub async fn assistant_set_model(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    provider: Preset,
    model: String,
) -> CmdResult<AssistantStatus> {
    let _busy = gate.begin()?;
    let id = model.trim();
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(CmdError::user("Enter the model's ID, as the service writes it."));
    }
    let mut connection = Connection::load(&ctx);
    let listed = lock(&gate.lists).get(&provider).and_then(|models| models.iter().find(|model| model.id == id)).cloned();
    let known = connection.models.get(&provider).filter(|model| model.id == id).cloned();
    connection.models.insert(provider, listed.or(known).unwrap_or_else(|| ModelOption::typed(provider, id)));
    connection.save(&ctx)?;
    status(&ctx).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::store::Store;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn model(id: &str, recommended: bool) -> ModelOption {
        ModelOption { recommended, ..ModelOption::typed(Preset::Custom, id) }
    }

    #[test]
    fn it_is_off_until_everything_is_there() {
        let ready = |connection: &Connection, saved: &[Preset]| connection.clone().status(saved.to_vec()).ready;
        let nothing = Connection::default();
        assert_eq!(nothing.clone().status(vec![Preset::Anthropic]).provider, None);
        assert!(!ready(&nothing, &[Preset::Anthropic]));

        let claude = nothing.clone().connected(Preset::Anthropic, String::new(), &suggested_models(Preset::Anthropic));
        assert!(ready(&claude, &[Preset::Anthropic]));
        // The key was removed outside Hearth.
        assert!(!ready(&claude, &[Preset::OpenAi]));

        // Ollama needs no key, but it needs a model.
        assert!(!ready(&nothing.clone().connected(Preset::Ollama, String::new(), &[]), &[]));
        assert!(ready(&nothing.clone().connected(Preset::Ollama, String::new(), &[model("one", false)]), &[]));
        let two = nothing.connected(Preset::Ollama, String::new(), &[model("one", false), model("two", false)]);
        assert!(!ready(&two, &[]), "there's no obvious choice between two");
    }

    #[test]
    fn switching_back_remembers_the_model() {
        let start = Connection::default().connected(Preset::Anthropic, String::new(), &suggested_models(Preset::Anthropic));
        let mut connection = start.clone();
        connection.models.insert(Preset::Anthropic, ModelOption::typed(Preset::Anthropic, "claude-haiku-5-5"));
        let connection = connection
            .connected(Preset::OpenAi, String::new(), &suggested_models(Preset::OpenAi))
            .connected(Preset::Anthropic, String::new(), &suggested_models(Preset::Anthropic));
        assert_eq!(connection.models[&Preset::Anthropic].id, "claude-haiku-5-5");
        assert_eq!(connection.models[&Preset::OpenAi].id, suggested_models(Preset::OpenAi)[0].id);

        // A model that's gone from this PC is replaced, one a service doesn't
        // list stays: some only list part of what they have.
        let local = Connection::default().connected(Preset::Ollama, String::new(), &[model("old", false)]);
        assert_eq!(local.connected(Preset::Ollama, String::new(), &[model("new", false)]).models[&Preset::Ollama].id, "new");
        let mut preview = start;
        preview.models.insert(Preset::Anthropic, ModelOption::typed(Preset::Anthropic, "claude-preview"));
        let preview = preview.connected(Preset::Anthropic, String::new(), &suggested_models(Preset::Anthropic));
        assert_eq!(preview.models[&Preset::Anthropic].id, "claude-preview");
    }

    #[test]
    fn another_server_starts_without_the_last_ones_model() {
        let first = Connection::default().connected(Preset::Custom, "http://localhost:1".into(), &[model("a", false)]);
        let again = first.clone().connected(Preset::Custom, "http://localhost:1".into(), &[model("a", false), model("b", false)]);
        assert_eq!(again.models[&Preset::Custom].id, "a");
        let moved = first.connected(Preset::Custom, "http://localhost:2".into(), &[model("a", false), model("b", false)]);
        assert_eq!(moved.custom_base, "http://localhost:2");
        assert!(moved.models.is_empty());
        let mut gone = moved;
        gone.forget(Preset::Custom);
        assert_eq!(gone, Connection::default());
    }

    #[test]
    fn settings_from_other_versions_leave_it_off() {
        let store = Store::open_in_memory().unwrap();
        // What Hearth 0.2.13 saved.
        store.set_setting("assistant.provider", &json!({ "provider": "anthropic" })).unwrap();
        store.set_setting("assistant.model", &"claude-opus-5-5").unwrap();
        assert_eq!(store.get_setting::<Connection>(KEY).unwrap(), None);
        // A service this version doesn't know.
        store.set_setting(KEY, &json!({ "provider": "something-new" })).unwrap();
        assert!(store.get_setting::<Connection>(KEY).is_err());

        let connection = Connection::default().connected(Preset::OllamaCloud, String::new(), &[model("one", false)]);
        store.set_setting(KEY, &connection).unwrap();
        assert_eq!(store.get_setting::<Connection>(KEY).unwrap(), Some(connection));
    }

    #[test]
    fn keys_are_checked_before_anything_is_sent() {
        let key = |typed: &str, copied: Option<&str>| entered_key(Preset::Anthropic, typed, copied.map(Into::into));
        assert_eq!(key("  ", None).unwrap(), None);
        assert_eq!(key(" sk-ant-fixture-0123456789 ", None).unwrap().unwrap(), "sk-ant-fixture-0123456789");
        assert_eq!(key("ignored", Some("sk-ant-fixture-0123456789\n")).unwrap().unwrap(), "sk-ant-fixture-0123456789");
        assert!(key("", Some(" ")).unwrap_err().to_string().contains("clipboard is empty"));
        // Something else was copied. It isn't repeated in the message.
        let error = key("", Some("my shopping list")).unwrap_err().to_string();
        assert!(!error.contains("shopping"), "{error}");
        assert_eq!(entered_key(Preset::Ollama, "anything", None).unwrap(), None);
    }

    #[test]
    fn tests_never_reach_a_real_service() {
        let here = || Some("http://127.0.0.1:9000/".to_owned());
        for preset in Preset::ALL {
            for server in [None, Some(String::new()), Some("https://example.com".to_owned())] {
                assert_eq!(test_base(preset, "https://example.com/v1", server), Err(AssistantError::Network), "{preset:?}");
            }
        }
        assert_eq!(test_base(Preset::OpenAi, "", here()).unwrap(), "http://127.0.0.1:9000/openai/v1");
        assert_eq!(test_base(Preset::OllamaCloud, "", here()).unwrap(), "http://127.0.0.1:9000/ollama-cloud");
        // Ollama runs on this PC, but the tests must not find the real one.
        assert_eq!(test_base(Preset::Ollama, "", here()).unwrap(), "http://127.0.0.1:9000/ollama/v1");
        assert_eq!(test_base(Preset::Custom, "http://localhost:9000/v1", None).unwrap(), "http://localhost:9000/v1");
    }

    #[test]
    fn it_knows_when_a_chat_stays_on_this_pc() {
        for (preset, base, model, here) in [
            (Preset::Ollama, "", "qwen3.5:9b", true),
            (Preset::Ollama, "", "gpt-oss:120b-cloud", false),
            (Preset::Ollama, "", "glm-5:cloud", false),
            (Preset::LmStudio, "", "example-9b", true),
            (Preset::OllamaCloud, "", "gemma4:31b", false),
            (Preset::Anthropic, "", "claude-opus-5-6", false),
            (Preset::Custom, "http://localhost:8080/v1", "any", true),
            (Preset::Custom, "http://[::1]:8080/v1", "any", true),
            (Preset::Custom, "https://example.com/v1", "any", false),
        ] {
            assert_eq!(runs_here(preset, base, model), here, "{preset:?} {base} {model}");
        }
    }

    async fn server(status: u16, body: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/models")).respond_with(ResponseTemplate::new(status).set_body_json(body)).mount(&server).await;
        server
    }

    #[tokio::test]
    async fn connecting_lists_the_models_and_keeps_a_key_it_could_not_check() {
        let look = async |server: &MockServer, preset: Preset| {
            look_up(&Client::new(preset, Some(&server.uri()), Some("sk-fixture-0123456789")).unwrap(), preset).await
        };
        let good = server(200, json!({ "data": [{ "id": "claude-opus-5-6" }] })).await;
        let (models, note) = look(&good, Preset::Anthropic).await.unwrap();
        assert_eq!((models[0].name.as_str(), note), ("Claude Opus 5.6", None));

        let wrong = server(401, json!({ "error": { "message": "invalid x-api-key" } })).await;
        assert!(look(&wrong, Preset::Anthropic).await.unwrap_err().to_string().contains("didn't accept your API key"));
        // Google's own words for it, with a status that usually means something else.
        let google = server(400, json!({ "error": { "code": 400, "message": "Please pass a valid API key", "status": "INVALID_ARGUMENT" } })).await;
        assert!(look(&google, Preset::Gemini).await.unwrap_err().to_string().contains("didn't accept your API key"));
        let unscoped = server(400, json!({ "error": { "message": "This API key is not scoped to a workspace" } })).await;
        assert!(look(&unscoped, Preset::Anthropic).await.unwrap_err().to_string().contains("workspace"));

        // Busy, or not allowed to list: the usual choices, and a reason.
        let limited = server(403, json!({ "error": { "message": "permission" } })).await;
        let (models, note) = look(&limited, Preset::OpenAi).await.unwrap();
        assert_eq!(models, suggested_models(Preset::OpenAi));
        assert!(note.unwrap().contains("isn't allowed to list OpenAI's models"));
        // For a server on this PC, no answer means it isn't ready.
        assert!(look(&limited, Preset::LmStudio).await.is_err());
    }

    #[tokio::test]
    async fn a_custom_server_gets_its_key_and_nothing_else_does() {
        let server = MockServer::start().await;
        Mock::given(path("/models"))
            .and(header("authorization", "Bearer fixture-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "mine" }] })))
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::new(Preset::Custom, Some(&server.uri()), Some("fixture-key")).unwrap();
        assert_eq!(look_up(&client, Preset::Custom).await.unwrap().0[0].id, "mine");
        // Something that isn't an AI service is listening there.
        let other = MockServer::start().await;
        let client = Client::new(Preset::Custom, Some(&other.uri()), None).unwrap();
        assert!(look_up(&client, Preset::Custom).await.unwrap_err().to_string().contains("address doesn't work"));
    }
}
