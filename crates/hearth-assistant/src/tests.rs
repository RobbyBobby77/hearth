use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn input() -> SetupInput {
    SetupInput {
        game: "Game.exe\nData/\nData/Mods/\nData/Mods/existing.png".into(),
        archive: "Sky/new.png".into(),
        instructions: String::new(),
    }
}

fn suggestion(folder: &str) -> Advice {
    Advice {
        decision: Decision::Suggest,
        folder: Some(folder.into()),
        reason: "Matching layout".into(),
    }
}

#[test]
fn only_existing_relative_subdirectories_are_shown() {
    let listing = SetupInput { game: "Game.exe\nData/Mods/existing.png\nSaveGames/\nProfiles/one/\n../Data/\nC:/Game/\nData/../Mods/\nData:file/".into(), ..input() };
    for invalid in [
        "",
        ".",
        "/",
        "..",
        "../Data",
        "C:/Game",
        "Data/../Mods",
        "Mods",
        "Game.exe",
        "Data/Mods/existing.png",
        "SaveGames",
        "Profiles/one",
        "Data:file",
    ] {
        assert_eq!(
            suggestion(invalid).checked(&listing).decision,
            Decision::Review,
            "{invalid}"
        );
    }
    assert_eq!(
        suggestion("Data/Mods").checked(&input()).folder.as_deref(),
        Some("Data/Mods")
    );
}

#[test]
fn suspect_payloads_revert_to_review_without_repeating_the_advice() {
    for archive in [
        "x.png\n../escape",
        "x.png\nfolder/launch.EXE",
        "bin/library.dll",
        r".\file",
        "conflict.lnk",
        "C:/temp",
        "empty/",
        "EXISTING.png",
        "Data/Mods/existing.png",
    ] {
        let listing = SetupInput {
            archive: archive.into(),
            ..input()
        };
        let answer = suggestion("Data/Mods").checked(&listing);
        assert!(answer.folder.is_none(), "{archive}");
        assert_ne!(answer.reason, "Matching layout");
    }
}

#[test]
fn setup_is_bounded_and_contains_only_user_fields() {
    let mut listing = input();
    let messages = listing.messages().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(messages[1]["content"].as_str().unwrap()).unwrap(),
        json!(listing)
    );
    listing.instructions = "x".repeat(MAX_INPUT);
    assert!(matches!(listing.messages(), Err(Error::SetupInput)));
    assert!(matches!(
        SetupInput {
            game: String::new(),
            ..input()
        }
        .messages(),
        Err(Error::SetupInput)
    ));
    assert!(serde_json::from_value::<Message>(json!({"role":"system","content":"hi"})).is_err());
}

async fn server(entry: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models":[entry]})))
        .mount(&server)
        .await;
    server
}

async fn local() -> (MockServer, LocalModel) {
    let server = server(json!({"name":MODEL,"digest":DIGEST})).await;
    let client = LocalModel::on_port(server.address().port()).await.unwrap();
    (server, client)
}

#[tokio::test]
async fn refuses_remote_aliases_wrong_digests_and_unrelated_models() {
    for entry in [
        json!({"name":MODEL, "digest":DIGEST, "remote_host":"elsewhere"}),
        json!({"name":MODEL, "digest":DIGEST, "remote_model":"other"}),
        json!({"name":MODEL, "digest":"different"}),
        json!({"name":"other", "digest":DIGEST}),
    ] {
        let server = server(entry).await;
        assert!(matches!(
            LocalModel::on_port(server.address().port()).await,
            Err(Error::Model)
        ));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn chat_never_sends_oversized_or_empty_input() {
    let (server, model) = local().await;
    for text in [" ".to_owned(), "a".repeat(MAX_INPUT + 1)] {
        assert!(matches!(
            model
                .chat(&[Message {
                    role: Role::User,
                    content: text
                }])
                .await,
            Err(Error::ChatInput)
        ));
    }
    assert!(model.chat(&[]).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn chat_uses_plain_messages_without_tools() {
    let (server, model) = local().await;
    Mock::given(method("POST")).and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "done":true,"done_reason":"stop","message":{"role":"assistant","content":"Check for conflicts."}
        }))).mount(&server).await;
    let reply = model
        .chat(&[Message {
            role: Role::User,
            content: "My mod didn't load.".into(),
        }])
        .await
        .unwrap();
    assert_eq!(reply, "Check for conflicts.");
    let req = server.received_requests().await.unwrap()[1]
        .body_json::<Value>()
        .unwrap();
    assert_eq!(req["model"], MODEL);
    assert_eq!(req["think"], false);
    assert_eq!(req["messages"][0]["role"], "system");
    assert_eq!(req["messages"][1]["role"], "user");
    assert!(req.get("tools").is_none());
}

#[tokio::test]
async fn does_not_follow_redirects_accept_truncation_or_expose_error_text() {
    let (server, model) = local().await;
    for response in [
        ResponseTemplate::new(307).insert_header("location", "/api/tags"),
        ResponseTemplate::new(500).set_body_string("sensitive diagnostic"),
        ResponseTemplate::new(200).set_body_string("a".repeat(MAX_REPLY_BYTES + 1)),
        ResponseTemplate::new(200).set_body_json(json!({"done":true,"done_reason":"length",
            "message":{"role":"assistant","content":"sensitive diagnostic"}})),
    ] {
        let _mock = Mock::given(path("/api/chat"))
            .respond_with(response)
            .mount_as_scoped(&server)
            .await;
        let err = model.setup(&input()).await.unwrap_err();
        assert!(!err.to_string().contains("sensitive"));
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 5);
}
