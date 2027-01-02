//! The loop around the model: tools, approvals, limits and recovery.

use super::messages::{MODEL, calls, text};
use super::*;
use crate::{
    AssistantError, Content, DECLINED, MAX_TOOL_ROUNDS, RunOutcome, StopKind, StreamPiece, declined_result, run_turn, tool_label,
    tool_result_message,
};

async fn run(fake: &Fake, messages: &mut Vec<Message>, ran: &Arc<AtomicUsize>) -> RunOutcome {
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", messages, &mut 0, &host_ok(ran.clone()), &mut |_| {}).await.unwrap()
}

#[tokio::test]
async fn a_skill_is_read_without_asking_the_app() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("a", "read_skill", r#"{"name":"game-setup"}"#)]),
        1 => calls(&[("b", "read_skill", r#"{"name":"hacking"}"#)]),
        _ => text("Which game?", "end_turn"),
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    run(&fake, &mut question(), &ran).await;
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let results = fake.body(2)["messages"].clone();
    let guide = results[2]["content"][0]["content"].as_str().unwrap();
    assert!(guide.contains("Set up a game Firefellow doesn't support") && guide.contains("propose_game_setup"));
    // An unknown name comes back with the ones that exist.
    let error = &results[4]["content"][0];
    assert_eq!(error["is_error"], true);
    assert!(error["content"].as_str().unwrap().contains("game-setup"));
}

#[tokio::test]
async fn the_player_sees_each_step_as_it_starts() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[
            ("a", "read_skill", r#"{"name":"game-setup"}"#),
            ("b", "list_mods", "{}"),
            ("c", "set_mod_enabled", r#"{"mod_id":4,"enabled":false}"#),
            ("d", "delete_mods", "{}"),
        ]),
        _ => text("Done.", "end_turn"),
    })
    .await;
    let mut steps = Vec::new();
    let host = host_ok(Arc::default());
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut question(), &mut 0, &host, &mut |piece| {
        if let StreamPiece::Tool { label, skill } = piece {
            steps.push((label, skill));
        }
    })
    .await
    .unwrap();
    // Changes show as a card, and made-up tools never ran.
    assert_eq!(steps, [("Read the game setup guide", true), (tool_label("list_mods", &json!({})), false)]);
}

#[tokio::test]
async fn the_app_knows_which_words_are_already_kept() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("a", "list_mods", "{}")]),
        1 => text("One moment.", "pause_turn"),
        2 => calls(&[("b", "sort_plugins", "{}")]),
        _ => text("Unused.", "end_turn"),
    })
    .await;
    let mut seen = Vec::new();
    let mut messages = question();
    let host = host_ok(Arc::default());
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut messages, &mut 0, &host, &mut |piece| {
        seen.push(match piece {
            StreamPiece::Thinking(_) => "thinking",
            StreamPiece::Text(_) => "text",
            StreamPiece::Tool { .. } => "tool",
            StreamPiece::Kept => "kept",
        });
    })
    .await
    .unwrap();
    seen.dedup();
    // Kept once the results went in, and again after the pause. The last
    // round waits for the player, so the app still has to finish that one.
    assert_eq!(seen, ["thinking", "tool", "kept", "text", "kept", "thinking"]);
    assert_eq!(messages.len(), 5);
}

#[tokio::test]
async fn bad_input_never_runs_and_says_what_was_wrong() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[
            ("cut", "mod_details", r#"{"mod_id":"#),
            ("wrong", "mod_details", r#"{"mod_id":"SkyUI"}"#),
            ("made_up", "delete_mods", "{}"),
        ]),
        _ => text("Let me check.", "end_turn"),
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    run(&fake, &mut question(), &ran).await;
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let results = fake.body(1)["messages"][2]["content"].clone();
    for (index, said) in ["wasn't complete JSON", "input.mod_id must be a whole number", "no tool called delete_mods"].iter().enumerate() {
        assert_eq!(results[index]["is_error"], true);
        assert!(results[index]["content"].as_str().unwrap().contains(said), "{}", results[index]);
    }
}

#[tokio::test]
async fn a_change_waits_for_the_player_and_no_means_no() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("read", "list_mods", "{}"), ("change", "set_mod_enabled", r#"{"mod_id":4,"enabled":false}"#)]),
        _ => text("Okay, leaving it.", "end_turn"),
    })
    .await;
    let ran = Arc::new(AtomicUsize::new(0));
    let mut messages = question();
    let RunOutcome::NeedsConfirm { slots } = run(&fake, &mut messages, &ran).await else { panic!("expected to wait") };
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert!(slots[0].result.is_some());
    assert_eq!((slots[1].name.as_str(), slots[1].result.is_none()), ("set_mod_enabled", true));
    let results: Vec<_> = slots.into_iter().map(|slot| slot.result.unwrap_or_else(|| declined_result(slot.tool_use_id))).collect();
    messages.push(tool_result_message(&results));
    assert!(matches!(run(&fake, &mut messages, &ran).await, RunOutcome::Finished { stop: StopKind::EndTurn, .. }));
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert!(fake.body(1).to_string().contains(DECLINED));
}

#[tokio::test]
async fn a_failed_tool_is_told_to_the_model() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("m", "mod_details", r#"{"mod_id":4}"#)]),
        _ => text("That mod isn't installed.", "end_turn"),
    })
    .await;
    let host = |_: String, _: Value| -> ToolFuture { Box::pin(async { Err("No mod with that id.".into()) }) };
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut question(), &mut 0, &host, &mut |_| {}).await.unwrap();
    let result = &fake.body(1)["messages"][2]["content"][0];
    assert_eq!((&result["is_error"], &result["content"]), (&json!(true), &json!("No mod with that id.")));
}

#[tokio::test]
async fn huge_results_are_cut_to_size() {
    let fake = Fake::start(|n, _| match n {
        0 => calls(&[("m", "list_mods", "{}")]),
        _ => text("Lots.", "end_turn"),
    })
    .await;
    let host = |_: String, _: Value| -> ToolFuture { Box::pin(async { Ok(json!("é".repeat(40_000))) }) };
    run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut question(), &mut 0, &host, &mut |_| {}).await.unwrap();
    let body = fake.body(1);
    let result = body["messages"][2]["content"][0]["content"].as_str().unwrap();
    assert!(result.len() <= 24_003 && result.ends_with('…'));
}

#[tokio::test]
async fn it_stops_instead_of_running_on() {
    let fake = Fake::start(|_, _| calls(&[("loop", "list_mods", "{}")])).await;
    let ran = Arc::new(AtomicUsize::new(0));
    let RunOutcome::Finished { stop: StopKind::Stopped, notice: Some(notice) } = run(&fake, &mut question(), &ran).await else {
        panic!("expected to stop");
    };
    assert!(notice.contains("several steps"));
    assert_eq!(ran.load(Ordering::SeqCst), MAX_TOOL_ROUNDS as usize);
    assert_eq!(fake.requests(), MAX_TOOL_ROUNDS as usize);
}

#[tokio::test]
async fn every_way_an_answer_can_end_is_explained() {
    for (reason, kind, said) in [
        ("max_tokens", StopKind::MaxTokens, "cut off"),
        ("model_context_window_exceeded", StopKind::ContextFull, "Start a new chat"),
        ("refusal", StopKind::Refusal, "can't help with that one"),
    ] {
        let fake = Fake::start(move |_, _| text("partial", reason)).await;
        let RunOutcome::Finished { stop, notice: Some(notice) } = run(&fake, &mut question(), &Arc::default()).await else {
            panic!("{reason} had no notice");
        };
        assert_eq!(stop, kind);
        assert!(notice.contains(said), "{notice}");
    }
    // Ending without a word would look like Hearth broke.
    let fake = Fake::start(|_, _| text("", "end_turn")).await;
    let mut messages = question();
    let RunOutcome::Finished { stop: StopKind::EndTurn, notice: Some(notice) } = run(&fake, &mut messages, &Arc::default()).await else {
        panic!("an empty answer had no notice");
    };
    assert!(notice.contains("didn't get an answer"));
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn a_paused_answer_goes_on_by_itself() {
    let fake = Fake::start(|n, _| if n == 0 { text("One moment.", "pause_turn") } else { text("All set.", "end_turn") }).await;
    let mut messages = question();
    run(&fake, &mut messages, &Arc::default()).await;
    assert_eq!(fake.requests(), 2);
    assert_eq!(messages.len(), 3);
}

#[tokio::test]
async fn notes_that_stopped_being_valid_are_dropped_once() {
    // Anthropic refuses thinking that no longer matches its conversation.
    let fake = Fake::start(|_, body| {
        if body.to_string().contains("signature") {
            ResponseTemplate::new(400).set_body_json(json!({ "error": { "message": "thinking is bound to a different conversation" } }))
        } else {
            text("Still here.", "end_turn")
        }
    })
    .await;
    let mut messages: Vec<Message> = serde_json::from_value(json!([
        { "role": "user", "content": "Hi" },
        { "role": "assistant", "content": [
            { "type": "thinking", "thinking": "Hm.", "signature": "old" },
            { "type": "text", "text": "Hello." },
        ] },
        { "role": "user", "content": "Go on" },
    ]))
    .unwrap();
    assert!(matches!(run(&fake, &mut messages, &Arc::default()).await, RunOutcome::Finished { stop: StopKind::EndTurn, .. }));
    assert_eq!(fake.requests(), 2);
    let Content::Blocks(blocks) = &messages[1].content else { panic!("blocks") };
    assert_eq!(blocks.len(), 1);

    // With nothing left to drop, the refusal is reported instead of repeated.
    let fake = Fake::start(|_, _| ResponseTemplate::new(400)).await;
    let error = run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut question(), &mut 0, &host_ok(Arc::default()), &mut |_| {})
        .await
        .unwrap_err();
    assert_eq!(error, AssistantError::Rejected { status: 400 });
    assert_eq!(fake.requests(), 1);
}

#[tokio::test]
async fn too_many_or_repeated_calls_are_refused() {
    let many: Vec<String> = (0..33).map(|index| format!("id_{index}")).collect();
    for ids in [many, vec!["same".into(), "same".into()]] {
        let fake = Fake::start(move |_, _| {
            calls(&ids.iter().map(|id| (id.as_str(), "list_mods", "{}")).collect::<Vec<_>>())
        })
        .await;
        let mut messages = question();
        let error = run_turn(&fake.client(Preset::Anthropic), MODEL, "s", &mut messages, &mut 0, &host_ok(Arc::default()), &mut |_| {})
            .await
            .unwrap_err();
        assert_eq!(error, AssistantError::Incomplete);
        assert_eq!(messages.len(), 1);
    }
}
