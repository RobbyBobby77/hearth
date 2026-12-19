use crate::{
    CollectionRevision, CollectionSearch, DownloadLink, FileInfo, GameCategory, GameInfo, ModInfo,
    NexusClient, NexusError, NxmKey, RateLimits, UpdatePeriod, User,
};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[tokio::test]
async fn recent_updates_use_the_requested_window() {
    let server = MockServer::start().await;
    for (window, period) in [(UpdatePeriod::Day, "1d"), (UpdatePeriod::Week, "1w"), (UpdatePeriod::Month, "1m")] {
        Mock::given(method("GET"))
            .and(path("/v1/games/skyrimspecialedition/mods/updated.json"))
            .and(query_param("period", period))
            .respond_with(limits().set_body_json(json!([{
                "mod_id": 42, "latest_file_update": 1700000000, "latest_mod_activity": 1700100000
            }])))
            .expect(1)
            .mount(&server).await;
        let client = NexusClient::with_base_url("key".into(), "Hearth", "1.0", &format!("{}/v1", server.uri())).unwrap();
        let updates = client.recently_updated("skyrimspecialedition", window).await.unwrap();
        assert_eq!(updates[0].mod_id, 42);
        assert_eq!(updates[0].latest_file_update, Some(1700000000));
        assert_eq!(updates[0].latest_mod_activity, Some(1700100000));
        assert_eq!(client.rate_limits().await.hourly_remaining, Some(40));
    }
}

#[tokio::test]
async fn file_updates_follow_the_chain_and_skip_unavailable_files() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition/mods/42/files.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "files": [
                {"file_id": 1, "name": "Full", "category_name": "OLD_VERSION", "uploaded_timestamp": 100},
                {"file_id": 2, "name": "Full", "category_id": 7, "uploaded_timestamp": 200},
                {"file_id": 3, "name": "Full", "category_name": "MAIN", "uploaded_timestamp": 300, "version": "3.0"},
                {"file_id": 4, "name": "Full", "category_name": "ARCHIVED", "uploaded_timestamp": 400},
                {"file_id": 5, "name": "Full", "category_name": "OLD_VERSION", "uploaded_timestamp": 500},
                {"file_id": 6, "name": "Lite", "category_name": "MAIN", "uploaded_timestamp": 150},
                {"file_id": 7, "name": "Lite", "category_name": "MAIN", "uploaded_timestamp": 280},
                {"file_id": 8, "name": "Lite", "category_name": "ARCHIVED", "uploaded_timestamp": 600},
                {"file_id": 9, "name": "Extra", "category_id": 3, "uploaded_timestamp": 50}
            ],
            "file_updates": [
                {"old_file_id": 1, "new_file_id": 2},
                {"old_file_id": 2, "new_file_id": 3},
                {"old_file_id": 3, "new_file_id": 4},
                {"old_file_id": 4, "new_file_id": 1},
                {"old_file_id": 1, "new_file_id": 5}
            ]
        })))
        .expect(1)
        .mount(&server).await;
    let client = NexusClient::with_base_url("key".into(), "Hearth", "1.0", &format!("{}/v1", server.uri())).unwrap();
    let files = client.mod_files_with_updates("skyrimspecialedition", 42).await.unwrap();
    assert_eq!(files.successor(1).and_then(|f| f.version.as_deref()), Some("3.0"));
    assert_eq!(files.successor(6).map(|f| f.file_id), Some(7), "prefer the same variant name");
    assert_eq!(files.successor(7).map(|f| f.file_id), Some(3), "accept a newer MAIN file");
    assert!(files.successor(9).is_none(), "don't replace optional files with unrelated MAIN files");
    assert!(files.successor(99).is_none());
}

struct KeyOrPremium;

impl Respond for KeyOrPremium {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let has_key = request.url.query_pairs().any(|(key, _)| key == "key");
        if has_key {
            ResponseTemplate::new(200).set_body_json(json!([
                {
                    "name": "Nexus Global Content Delivery Network",
                    "short_name": "Nexus CDN",
                    "URI": "https://cf.example/file.7z"
                }
            ]))
        } else {
            ResponseTemplate::new(403).set_body_json(json!({"message": "premium required"}))
        }
    }
}

fn limits() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("x-rl-hourly-remaining", "40")
        .insert_header("x-rl-hourly-limit", "100")
        .insert_header("x-rl-hourly-reset", "2026-11-22T01:00:00Z")
        .insert_header("x-rl-daily-remaining", "2000")
        .insert_header("x-rl-daily-limit", "2500")
        .insert_header("x-rl-daily-reset", "2026-11-23")
}

async fn client(server: &MockServer) -> NexusClient {
    NexusClient::with_base_url(
        "test-key".into(),
        "Hearth",
        "1.2.3",
        &format!("{}/v1", server.uri()),
    )
    .unwrap()
}

#[tokio::test]
async fn validate_parses_the_user_and_records_rate_limits() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(limits().set_body_json(json!({
            "user_id": 42,
            "key": "test-key",
            "name": "HearthTester",
            "email": "sample-contact",
            "profile_url": "https://www.nexusmods.com/users/42",
            "is_premium?": true,
            "is_supporter?": false,
            "future_field": {"ok": true}
        })))
        .mount(&server)
        .await;

    let client = client(&server).await;
    assert_eq!(client.rate_limits().await, RateLimits::default());
    let user = client.validate().await.unwrap();
    assert_eq!(
        user,
        User {
            user_id: 42,
            name: "HearthTester".into(),
            is_premium: true,
            profile_url: "https://www.nexusmods.com/users/42".into(),
            is_supporter: false,
            email: Some("sample-contact".into()),
            key: Some("test-key".into()),
        }
    );
    let limits = client.rate_limits().await;
    assert_eq!(limits.hourly_remaining, Some(40));
    assert_eq!(limits.hourly_limit, Some(100));
    assert_eq!(limits.hourly_reset.as_deref(), Some("2026-11-22T01:00:00Z"));
    assert_eq!(limits.daily_remaining, Some(2000));
    assert_eq!(limits.daily_reset.as_deref(), Some("2026-11-23"));

    let requests = server.received_requests().await.unwrap();
    let headers = &requests[0].headers;
    assert_eq!(headers.get("apikey").unwrap().to_str().unwrap(), "test-key");
    assert_eq!(
        headers.get("user-agent").unwrap().to_str().unwrap(),
        "Hearth/1.2.3"
    );
    assert!(
        !headers
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("vortex")
    );
    assert_eq!(
        headers.get("application-name").unwrap().to_str().unwrap(),
        "Hearth"
    );
    assert_eq!(
        headers
            .get("application-version")
            .unwrap()
            .to_str()
            .unwrap(),
        "1.2.3"
    );
}

#[tokio::test]
async fn game_info_lists_categories() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1704,
            "name": "Skyrim Special Edition",
            "domain_name": "skyrimspecialedition",
            "categories": [
                { "category_id": 29, "name": "Armour", "parent_category": false },
                { "category_id": "42", "name": "User Interface" }
            ],
            "unused": true
        })))
        .mount(&server)
        .await;
    let client = client(&server).await;
    let game = client.game("skyrimspecialedition").await.unwrap();
    assert_eq!(
        game,
        GameInfo {
            id: 1704,
            name: "Skyrim Special Edition".into(),
            domain_name: Some("skyrimspecialedition".into()),
            categories: vec![
                GameCategory { category_id: 29, name: "Armour".into() },
                GameCategory { category_id: 42, name: "User Interface".into() },
            ],
        }
    );
}

#[tokio::test]
async fn mod_info_and_files_ignore_nulls_and_unknown_fields() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition/mods/12604.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "SkyUI",
            "summary": null,
            "mod_id": "12604",
            "version": "5.2",
            "author": "schlangster",
            "available": true,
            "contains_adult_content": 0,
            "unused": [1, 2]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition/mods/12604/files.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "files": [{
                "file_id": 35407,
                "name": "SkyUI",
                "version": "5.2",
                "category_name": null,
                "is_primary": true,
                "file_name": "SkyUI.7z",
                "size_in_bytes": 100,
                "changelog_html": null,
                "external_virus_scan_url": null,
                "unknown_future_field": true
            }],
            "file_updates": []
        })))
        .mount(&server)
        .await;

    let client = client(&server).await;
    let info = client
        .mod_info("skyrimspecialedition", 12604)
        .await
        .unwrap();
    assert_eq!(
        info,
        ModInfo {
            name: "SkyUI".into(),
            mod_id: 12604,
            version: Some("5.2".into()),
            author: Some("schlangster".into()),
            available: Some(true),
            ..ModInfo::default()
        }
    );
    let files = client
        .mod_files("skyrimspecialedition", 12604)
        .await
        .unwrap();
    assert_eq!(
        files,
        vec![FileInfo {
            file_id: 35407,
            name: "SkyUI".into(),
            version: Some("5.2".into()),
            is_primary: true,
            file_name: Some("SkyUI.7z".into()),
            size_in_bytes: Some(100),
            ..FileInfo::default()
        }]
    );
}

#[tokio::test]
async fn download_links_send_the_nxm_key_and_map_a_keyless_403() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/v1/games/skyrimspecialedition/mods/12604/files/35407/download_link.json",
        ))
        .respond_with(KeyOrPremium)
        .mount(&server)
        .await;

    let client = client(&server).await;
    let err = client
        .download_links("skyrimspecialedition", 12604, 35407, None)
        .await
        .unwrap_err();
    assert!(matches!(err, NexusError::PremiumRequired), "{err}");

    let links = client
        .download_links(
            "skyrimspecialedition",
            12604,
            35407,
            Some(&NxmKey {
                key: "abc123".into(),
                expires: Some(1_700_000_000),
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        links,
        vec![DownloadLink {
            name: "Nexus Global Content Delivery Network".into(),
            short_name: "Nexus CDN".into(),
            uri: "https://cf.example/file.7z".into(),
        }]
    );
    let requests = server.received_requests().await.unwrap();
    let premium = &requests[0].url;
    assert!(premium.query().is_none(), "{premium}");
    let keyed = requests[1].url.clone();
    let pairs: Vec<(String, String)> = keyed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(
        pairs.contains(&("key".into(), "abc123".into())),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("expires".into(), "1700000000".into())),
        "{pairs:?}"
    );
}

#[tokio::test]
async fn md5_search_accepts_a_list_or_one_object() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/md5_search/abc.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"mod": {"name": "A", "mod_id": 1}, "file_details": {"file_id": 2, "name": "A file"}}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/md5_search/def.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(
            {"mod": {"name": "B", "mod_id": 3}, "file_details": null}
        )))
        .mount(&server)
        .await;

    let client = client(&server).await;
    let hits = client.file_by_md5("fallout4", "abc").await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].mod_info.name, "A");
    assert_eq!(hits[0].mod_info.mod_id, 1);
    assert_eq!(hits[0].file_details.file_id, 2);
    let one = client.file_by_md5("fallout4", "def").await.unwrap();
    assert_eq!(one[0].mod_info.name, "B");
    assert_eq!(one[0].file_details, FileInfo::default());
}

#[tokio::test]
async fn http_errors_map_to_distinct_variants_and_429_keeps_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"message": "no"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/1.json"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "missing"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/1/files.json"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("x-rl-hourly-remaining", "0")
                .insert_header("x-rl-hourly-reset", "soon")
                .set_body_json(json!({"message": "slow down"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/2.json"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"message": "hidden"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/3.json"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let client = client(&server).await;
    assert!(matches!(
        client.validate().await.unwrap_err(),
        NexusError::Unauthorized
    ));
    assert!(matches!(
        client.mod_info("fallout4", 1).await.unwrap_err(),
        NexusError::NotFound(_)
    ));
    assert!(matches!(
        client.mod_info("fallout4", 2).await.unwrap_err(),
        NexusError::Forbidden(_)
    ));
    match client.mod_info("fallout4", 3).await.unwrap_err() {
        NexusError::Status {
            status: 500,
            message,
        } => assert!(message.contains("boom"), "{message}"),
        other => panic!("{other:?}"),
    }
    // Last: a 429 pauses the client. One that doesn't say the allowance is
    // spent backs off for a minute.
    let before = now();
    let Err(NexusError::RateLimited { retry_at: Some(retry_at) }) = client.mod_files("fallout4", 1).await else {
        panic!("a 429 reports when requests can start again");
    };
    assert!((before + 60..=now() + 60).contains(&retry_at), "{retry_at}");
    let limits = client.rate_limits().await;
    assert_eq!(limits.hourly_remaining, Some(0));
    assert_eq!(limits.hourly_reset.as_deref(), Some("soon"));
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn a_spent_allowance_holds_every_copy_of_the_client_until_it_comes_back() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/1.json"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("x-rl-hourly-remaining", "0")
                .insert_header("x-rl-daily-remaining", "0")
                .insert_header("x-rl-hourly-reset", "2099-01-01T00:00:00+00:00")
                .set_body_json(json!({"message": "Rate limit exceeded"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    // Nothing else may reach Nexus while the allowance is spent.
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/2.json"))
        .respond_with(limits().set_body_json(json!({"mod_id": 2, "name": "B"})))
        .expect(0)
        .mount(&server)
        .await;
    let client = client(&server).await;
    let before = now();
    let Err(NexusError::RateLimited { retry_at: Some(retry_at) }) = client.mod_info("fallout4", 1).await else {
        panic!("a spent allowance reports when it comes back");
    };
    // A reset time that far away is capped at an hour and a minute.
    assert!((before + 3660..=now() + 3660).contains(&retry_at), "{retry_at}");
    assert_eq!(client.paused_until(), Some(retry_at));
    for copy in [client.clone(), client.background()] {
        assert_eq!(
            copy.mod_info("fallout4", 2).await.unwrap_err(),
            NexusError::RateLimited { retry_at: Some(retry_at) }
        );
    }
}

#[tokio::test]
async fn background_copies_leave_the_last_requests_to_the_user() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/1.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-rl-hourly-remaining", "400")
                .insert_header("x-rl-daily-remaining", crate::quota::BACKGROUND_RESERVE.to_string().as_str())
                .set_body_json(json!({"mod_id": 1, "name": "A"})),
        )
        .expect(2)
        .mount(&server)
        .await;
    let client = client(&server).await;
    let background = client.background();
    // Until Nexus has said how much is left, background work may ask.
    assert_eq!(background.mod_info("fallout4", 1).await.unwrap().name, "A");
    assert_eq!(
        background.mod_info("fallout4", 1).await.unwrap_err(),
        NexusError::RateLimited { retry_at: None }
    );
    assert_eq!(client.paused_until(), None, "the reserve isn't a pause");
    assert_eq!(client.mod_info("fallout4", 1).await.unwrap().name, "A");
}

#[tokio::test]
async fn premium_word_on_a_keyed_403_is_still_premium_required() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/fallout4/mods/1/files/2/download_link.json"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": "Premium membership required"
        })))
        .mount(&server)
        .await;
    let client = client(&server).await;
    let err = client
        .download_links(
            "fallout4",
            1,
            2,
            Some(&NxmKey {
                key: "stale".into(),
                expires: Some(1),
            }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, NexusError::PremiumRequired), "{err}");
}

/// The live API repeats each flag with and without the question mark.
#[tokio::test]
async fn validate_accepts_the_live_shape_with_both_flag_spellings() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user_id": 7,
            "key": "k",
            "name": "Live",
            "is_premium?": true,
            "is_supporter?": false,
            "email": "sample-contact",
            "profile_url": "https://avatars.nexusmods.com/7/100",
            "is_supporter": false,
            "is_premium": true
        })))
        .mount(&server)
        .await;
    let user = client(&server).await.validate().await.unwrap();
    assert!(user.is_premium);
    assert!(!user.is_supporter);
    assert_eq!(user.name, "Live");
}

#[tokio::test]
async fn is_premium_without_a_question_mark_still_parses() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user_id": 1,
            "name": "Ada",
            "is_premium": false,
            "profile_url": null
        })))
        .mount(&server)
        .await;
    let user = client(&server).await.validate().await.unwrap();
    assert!(!user.is_premium);
    assert_eq!(user.profile_url, "");
}

fn json_body(request: &Request) -> serde_json::Value {
    serde_json::from_slice(&request.body).unwrap_or(serde_json::Value::Null)
}

struct RevisionBySlug;

impl Respond for RevisionBySlug {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let slug = json_body(request)["variables"]["slug"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let (status, body) = match slug.as_str() {
            "missing" => (
                200,
                json!({
                    "data": { "collectionRevision": null },
                    "errors": [{ "message": "Collection not found" }]
                }),
            ),
            "hidden" => (
                200,
                json!({
                    "errors": [{
                        "message": "You do not have permission to view this collection",
                        "extensions": { "code": "FORBIDDEN" }
                    }]
                }),
            ),
            "broken" => (
                200,
                json!({
                    "data": { "collectionRevision": null },
                    "errors": [{ "message": "something broke" }, { "message": "again" }]
                }),
            ),
            "nope" => (401, json!({ "message": "bad key" })),
            _ => (
                200,
                json!({
                    "data": {
                        "collectionRevision": {
                            "id": "99",
                            "revisionNumber": "4",
                            "adultContent": "true",
                            "fileSize": "12345",
                            "downloadLink": "/v1/collections/abcdef/revisions/4",
                            "status": "published",
                            "gameVersions": [
                                { "reference": "1.6.1170" },
                                { "reference": null }
                            ],
                            "collection": {
                                "id": 7,
                                "slug": "abcdef",
                                "name": "A Pack",
                                "summary": null,
                                "tileImage": { "url": "https://img/tile.png" },
                                "user": { "name": "Ada", "memberId": "15" },
                                "game": { "domainName": "skyrimspecialedition" },
                                "future": true
                            },
                            "modFiles": [
                                {
                                    "fileId": "35407",
                                    "optional": 1,
                                    "file": {
                                        "fileId": 35407,
                                        "modId": "12604",
                                        "name": "SkyUI",
                                        "version": "5.2",
                                        "size": "100",
                                        "sizeInBytes": "102400",
                                        "uri": "ab/cd/file",
                                        "mod": {
                                            "name": "SkyUI",
                                            "author": "schlangster",
                                            "version": "5.2",
                                            "pictureUrl": null,
                                            "summary": "ui"
                                        },
                                        "game": { "domainName": "skyrimspecialedition" }
                                    }
                                },
                                { "fileId": 1, "optional": false, "file": null }
                            ],
                            "unknown": { "x": 1 }
                        }
                    }
                }),
            ),
        };
        ResponseTemplate::new(status)
            .insert_header("x-rl-hourly-remaining", "7")
            .insert_header("x-rl-hourly-limit", "100")
            .set_body_json(body)
    }
}

#[tokio::test]
async fn collection_revision_omits_revision_for_latest_and_parses_lenient_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/graphql"))
        .respond_with(RevisionBySlug)
        .mount(&server)
        .await;

    let client = client(&server).await;
    let revision = client
        .collection_revision("abcdef", None, true)
        .await
        .unwrap();
    assert_eq!(revision.id, 99);
    assert_eq!(revision.revision_number, Some(4));
    assert!(revision.adult_content);
    assert_eq!(revision.file_size, Some(12_345));
    assert_eq!(
        revision.download_link.as_deref(),
        Some("/v1/collections/abcdef/revisions/4")
    );
    assert_eq!(revision.status.as_deref(), Some("published"));
    assert_eq!(
        revision.game_versions[0].reference.as_deref(),
        Some("1.6.1170")
    );
    assert!(revision.game_versions[1].reference.is_none());
    assert_eq!(revision.collection.slug, "abcdef");
    assert_eq!(revision.collection.name, "A Pack");
    assert!(revision.collection.summary.is_none());
    let tile = revision.collection.tile_image.unwrap();
    assert_eq!(tile.url.as_deref(), Some("https://img/tile.png"));
    let user = revision.collection.user.unwrap();
    assert_eq!(user.name, "Ada");
    assert_eq!(user.member_id, Some(15));
    assert_eq!(
        revision.collection.game.unwrap().domain_name.as_deref(),
        Some("skyrimspecialedition")
    );
    assert_eq!(revision.mod_files.len(), 2);
    assert!(revision.mod_files[0].optional);
    assert_eq!(revision.mod_files[0].file_id, 35407);
    let file = revision.mod_files[0].file.as_ref().unwrap();
    assert_eq!(file.mod_id, 12604);
    assert_eq!(file.size, Some(100));
    assert_eq!(file.size_in_bytes, Some(102_400));
    assert_eq!(file.uri.as_deref(), Some("ab/cd/file"));
    let parent = file.mod_info.as_ref().unwrap();
    assert_eq!(parent.author.as_deref(), Some("schlangster"));
    assert!(parent.picture_url.is_none());
    assert_eq!(parent.summary.as_deref(), Some("ui"));
    assert!(!revision.mod_files[1].optional);
    assert!(revision.mod_files[1].file.is_none());
    assert_eq!(client.rate_limits().await.hourly_remaining, Some(7));

    let numbered = client
        .collection_revision("abcdef", Some(4), false)
        .await
        .unwrap();
    assert_eq!(numbered.revision_number, Some(4));

    let requests = server.received_requests().await.unwrap();
    let latest = json_body(&requests[0]);
    let latest_query = latest["query"].as_str().unwrap();
    assert!(!latest_query.contains("$revision"), "{latest_query}");
    assert!(
        !latest_query.contains("revision: $revision"),
        "{latest_query}"
    );
    assert!(latest_query.contains("viewAdultContent: $viewAdultContent"));
    assert!(latest_query.contains("optional"));
    assert!(latest_query.contains("sizeInBytes"));
    assert!(latest.get("revision").is_none());
    assert!(latest["variables"].get("revision").is_none(), "{latest}");
    assert_eq!(latest["variables"]["slug"], "abcdef");
    assert_eq!(latest["variables"]["viewAdultContent"], true);
    assert_eq!(
        requests[0]
            .headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap(),
        "application/json"
    );
    assert_eq!(
        requests[0].headers.get("apikey").unwrap().to_str().unwrap(),
        "test-key"
    );
    assert_eq!(requests[0].url.path(), "/v2/graphql");

    let at = json_body(&requests[1]);
    let at_query = at["query"].as_str().unwrap();
    assert!(at_query.contains("$revision: Int!"), "{at_query}");
    assert!(at_query.contains("revision: $revision"), "{at_query}");
    assert_eq!(at["variables"]["revision"], 4);
    assert_eq!(at["variables"]["viewAdultContent"], false);
}

#[tokio::test]
async fn graphql_errors_map_to_not_found_forbidden_and_graphql() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/graphql"))
        .respond_with(RevisionBySlug)
        .mount(&server)
        .await;
    let client = client(&server).await;

    match client
        .collection_revision("missing", None, true)
        .await
        .unwrap_err()
    {
        NexusError::NotFound(message) => {
            assert!(
                message.to_ascii_lowercase().contains("not found"),
                "{message}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(client.rate_limits().await.hourly_remaining, Some(7));

    match client
        .collection_revision("hidden", None, true)
        .await
        .unwrap_err()
    {
        NexusError::Forbidden(message) => {
            assert!(
                message.to_ascii_lowercase().contains("permission"),
                "{message}"
            )
        }
        other => panic!("{other:?}"),
    }

    match client
        .collection_revision("broken", None, false)
        .await
        .unwrap_err()
    {
        NexusError::Graphql { messages } => {
            assert_eq!(
                messages,
                vec!["something broke".to_string(), "again".to_string()]
            );
        }
        other => panic!("{other:?}"),
    }

    assert!(matches!(
        client
            .collection_revision("nope", None, false)
            .await
            .unwrap_err(),
        NexusError::Unauthorized
    ));
}

#[tokio::test]
async fn collection_download_links_accept_both_response_shapes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/collections/rev/download"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-rl-hourly-remaining", "3")
                .set_body_json(json!({
                    "download_links": [{
                        "name": "Nexus Global Content Delivery Network",
                        "short_name": "Nexus CDN",
                        "URI": "https://cf.example/collection.7z"
                    }]
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/collections/one/download"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "download_link": {
                "name": "Amsterdam",
                "short_name": "AMS",
                "URI": "https://ams.example/collection.7z"
            }
        })))
        .mount(&server)
        .await;

    let client = client(&server).await;
    let links = client
        .collection_download_links("/v1/collections/rev/download")
        .await
        .unwrap();
    assert_eq!(
        links,
        vec![DownloadLink {
            name: "Nexus Global Content Delivery Network".into(),
            short_name: "Nexus CDN".into(),
            uri: "https://cf.example/collection.7z".into(),
        }]
    );
    assert_eq!(client.rate_limits().await.hourly_remaining, Some(3));

    let one = client
        .collection_download_links("/v1/collections/one/download")
        .await
        .unwrap();
    assert_eq!(one[0].uri, "https://ams.example/collection.7z");
    assert_eq!(one[0].short_name, "AMS");
    assert_eq!(client.rate_limits().await.hourly_remaining, Some(3));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.path(), "/v1/collections/rev/download");
    assert_eq!(requests[0].method.as_str(), "GET");
    assert_eq!(requests[1].url.path(), "/v1/collections/one/download");
}

#[tokio::test]
async fn search_collections_sends_the_filter_and_no_sort() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "collectionsV2": {
                    "totalCount": "2",
                    "nodes": [
                        {
                            "slug": "abcdef",
                            "name": "Sky Pack",
                            "summary": "ui",
                            "tileImage": { "url": "https://img/a.png" },
                            "endorsements": "10",
                            "totalDownloads": 20,
                            "latestPublishedRevision": {
                                "revisionNumber": 3,
                                "adultContent": false
                            },
                            "user": { "name": "Ada" }
                        },
                        {
                            "slug": "bbbbbb",
                            "name": "Adult",
                            "summary": null,
                            "tileImage": null,
                            "endorsements": null,
                            "totalDownloads": null,
                            "latestPublishedRevision": {
                                "revisionNumber": "8",
                                "adultContent": "true"
                            },
                            "user": null
                        }
                    ]
                }
            }
        })))
        .mount(&server)
        .await;

    let client = client(&server).await;
    let page = client
        .search_collections("skyrimspecialedition", Some("  sky ui  "), 20, 5)
        .await
        .unwrap();
    assert_eq!(
        page,
        CollectionSearch {
            total_count: 2,
            nodes: vec![
                crate::CollectionSummary {
                    slug: "abcdef".into(),
                    name: "Sky Pack".into(),
                    summary: Some("ui".into()),
                    tile_image_url: Some("https://img/a.png".into()),
                    endorsements: Some(10),
                    total_downloads: Some(20),
                    latest_revision_number: Some(3),
                    adult: false,
                    author_name: Some("Ada".into()),
                },
                crate::CollectionSummary {
                    slug: "bbbbbb".into(),
                    name: "Adult".into(),
                    latest_revision_number: Some(8),
                    adult: true,
                    ..crate::CollectionSummary::default()
                }
            ],
        }
    );

    let plain = client
        .search_collections("skyrimspecialedition", None, 20, 0)
        .await
        .unwrap();
    assert_eq!(plain.total_count, 2);

    let requests = server.received_requests().await.unwrap();
    let searched = json_body(&requests[0]);
    let query = searched["query"].as_str().unwrap();
    assert!(query.contains("collectionsV2"));
    assert!(!query.to_ascii_lowercase().contains("sort"), "{query}");
    assert!(searched["variables"].get("sort").is_none(), "{searched}");
    assert_eq!(searched["variables"]["count"], 20);
    assert_eq!(searched["variables"]["offset"], 5);
    assert_eq!(
        searched["variables"]["filter"]["gameDomain"],
        json!([{ "op": "EQUALS", "value": "skyrimspecialedition" }])
    );
    assert_eq!(
        searched["variables"]["filter"]["generalSearch"],
        json!([{ "op": "WILDCARD", "value": "sky ui" }])
    );
    assert_eq!(searched["variables"]["filter"]["op"], "AND");

    let unfiltered = json_body(&requests[1]);
    assert!(
        unfiltered["variables"]["filter"]
            .get("generalSearch")
            .is_none(),
        "{unfiltered}"
    );
    assert_eq!(unfiltered["variables"]["filter"]["op"], "AND");
    assert!(unfiltered["variables"].get("sort").is_none());
}

#[tokio::test]
async fn collection_inputs_are_rejected_before_the_network() {
    let client =
        NexusClient::with_base_url("k".into(), "Hearth", "1", "http://127.0.0.1:9/v1").unwrap();
    assert!(matches!(
        client
            .collection_revision(" ", None, false)
            .await
            .unwrap_err(),
        NexusError::Invalid(_)
    ));
    assert!(matches!(
        client.collection_download_links("").await.unwrap_err(),
        NexusError::Invalid(_)
    ));
    assert!(matches!(
        client
            .collection_download_links("//evil.example/x")
            .await
            .unwrap_err(),
        NexusError::Invalid(_)
    ));
    assert!(matches!(
        client.search_collections("", None, 1, 0).await.unwrap_err(),
        NexusError::Invalid(_)
    ));
}

#[test]
fn collection_types_round_trip_through_serde() {
    let revision = CollectionRevision {
        id: 1,
        revision_number: Some(2),
        adult_content: true,
        ..CollectionRevision::default()
    };
    let json = serde_json::to_string(&revision).unwrap();
    let again: CollectionRevision = serde_json::from_str(&json).unwrap();
    assert_eq!(again, revision);
    assert!(json.contains("revisionNumber"));
    assert!(json.contains("adultContent"));
}

#[tokio::test]
async fn search_mods_reads_a_list_or_a_wrapped_object() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition/mods/search.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "name": "SkyUI",
                "mod_id": 12604,
                "version": "5.2",
                "author": "schlangster",
                "summary": "A menu mod"
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let api = client(&server).await;
    let hits = api.search_mods("skyrimspecialedition", "  skyui ").await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "SkyUI");
    assert_eq!(hits[0].mod_id, 12604);
    let requests = server.received_requests().await.unwrap();
    let terms = requests[0]
        .url
        .query_pairs()
        .find(|(key, _)| key == "terms")
        .map(|(_, value)| value.into_owned());
    assert_eq!(terms.as_deref(), Some("skyui"));

    let wrapped = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/games/skyrimspecialedition/mods/search.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "name": "SkyUI", "mod_id": 1 }]
        })))
        .mount(&wrapped)
        .await;
    let again = client(&wrapped).await.search_mods("skyrimspecialedition", "sky").await.unwrap();
    assert_eq!(again[0].name, "SkyUI");

    let offline = NexusClient::with_base_url("k".into(), "Hearth", "1", "http://127.0.0.1:9/v1").unwrap();
    assert!(matches!(offline.search_mods("skyrim", "  ").await.unwrap_err(), NexusError::Invalid(_)));
}
