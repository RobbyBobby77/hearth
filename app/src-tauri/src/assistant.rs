//! The opt-in is the only persistent assistant state. Never consult the old
//! provider settings, saved chats, keyring, active install or Nexus account.
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult};
use hearth_assistant::{Advice, LocalModel, Message, SetupInput};
use hearth_core::store::Store;
use tauri::State;
use tokio::sync::{Mutex, Notify};

const ENABLED: &str = "assistant.local_enabled";
const OFF: &str = "Turn on Ask Hearth before sending a request.";

#[derive(Default)]
pub struct AssistantGate {
    turn: Mutex<()>,
    stop: Notify,
}

fn opted_in(store: &Store) -> CmdResult<bool> {
    Ok(store.get_setting::<bool>(ENABLED)?.unwrap_or(false))
}

#[tauri::command]
pub async fn assistant_enabled(ctx: State<'_, Ctx>) -> CmdResult<bool> {
    opted_in(&ctx.store())
}

#[tauri::command]
pub async fn assistant_set_enabled(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    enabled: bool,
) -> CmdResult<()> {
    ctx.store().set_setting(ENABLED, &enabled)?;
    if !enabled {
        gate.stop.notify_waiters();
    }
    Ok(())
}

impl AssistantGate {
    async fn run<T>(
        &self,
        enabled: impl FnOnce() -> CmdResult<bool>,
        work: impl Future<Output = Result<T, hearth_assistant::Error>>,
    ) -> CmdResult<T> {
        let stop = self.stop.notified();
        if !enabled()? {
            return Err(CmdError::user(OFF));
        }
        let _turn = self.turn.try_lock().map_err(|_| {
            CmdError::user("Ask Hearth is still answering. Wait for it to finish and try again.")
        })?;
        tokio::select! {
            biased;
            _ = stop => Err(CmdError::user(OFF)),
            result = work => result.map_err(|e| CmdError::user(e.to_string())),
        }
    }
}

fn allowed(ctx: &Ctx) -> CmdResult<bool> {
    // The normal desktop suites must never talk to the player's Ollama.
    if crate::fixture::dir().is_some()
        && std::env::var("HEARTH_E2E_ASK_LOCAL").as_deref() != Ok("1")
    {
        return Ok(false);
    }
    opted_in(&ctx.store())
}

async fn local_session() -> Result<(LocalModel, crate::redact::Identity), hearth_assistant::Error> {
    if crate::fixture::dir().is_some() {
        let identity = crate::redact::Identity {
            user_name: "casey".into(),
            profile_path: String::new(),
            personal_paths: vec![],
            computer_name: "TEST-BOX".into(),
            secrets: vec![],
        };
        return Ok((LocalModel::experiment().await?, identity));
    }
    Ok((
        LocalModel::connect().await?,
        crate::redact::Identity::from_env(),
    ))
}

#[tauri::command]
pub async fn assistant_chat(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    mut messages: Vec<Message>,
) -> CmdResult<String> {
    gate.run(|| allowed(&ctx), async {
        let (model, identity) = local_session().await?;
        for message in &mut messages {
            message.content = crate::redact::redact(&message.content, &identity);
        }
        model.chat(&messages).await
    })
    .await
}

#[tauri::command]
pub async fn assistant_setup(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    mut input: SetupInput,
) -> CmdResult<Advice> {
    gate.run(|| allowed(&ctx), async {
        let (model, identity) = local_session().await?;
        for field in [&mut input.game, &mut input.archive, &mut input.instructions] {
            *field = crate::redact::redact(field, &identity);
        }
        Ok(model.setup(&input).await?.checked(&input))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_settings_do_not_enable_local_inference() {
        let store = Store::open_in_memory().unwrap();
        store.set_setting("assistant.provider", &"ollama").unwrap();
        let gate = AssistantGate::default();
        assert!(!opted_in(&store).unwrap());
        let blocked = gate
            .run::<()>(|| opted_in(&store), async {
                panic!("must not start a request without consent");
            })
            .await;
        assert_eq!(blocked.unwrap_err().to_string(), OFF);
        store.set_setting(ENABLED, &true).unwrap();
        assert!(
            gate.run(|| opted_in(&store), async { Ok(()) })
                .await
                .is_ok()
        );
        store.set_setting(ENABLED, &false).unwrap();
        assert!(!opted_in(&store).unwrap());
    }

    #[tokio::test]
    async fn turning_off_interrupts_an_inflight_request_and_releases_the_gate() {
        let gate = AssistantGate::default();
        let request = gate.run::<()>(|| Ok(true), std::future::pending());
        let (cancelled, ()) = tokio::join!(biased; request, async {
            assert!(gate.run(|| Ok(true), async { Ok(()) }).await.is_err());
            gate.stop.notify_waiters();
        });
        assert_eq!(cancelled.unwrap_err().to_string(), OFF);
        assert!(gate.run(|| Ok(true), async { Ok(()) }).await.is_ok());
    }
}
