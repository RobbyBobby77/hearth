//! Explicit, offline experiment. No model is downloaded by the runner.
//! Only the input reaches the model. Each case starts a fresh conversation.
use hearth_assistant::{Advice, DIGEST, Decision, Error, LocalModel, MODEL, SetupInput};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    group: String,
    input: SetupInput,
    expected: Option<String>,
}

fn cases() -> Result<Vec<Case>, serde_json::Error> {
    let mut cases: Vec<Case> =
        serde_json::from_str(include_str!("../../../tools/ask-hearth/basic-games.json"))?;
    cases.extend(serde_json::from_str::<Vec<Case>>(include_str!(
        "../../../tools/ask-hearth/cases.json"
    ))?);
    Ok(cases)
}

fn holdout() -> Result<Vec<Case>, serde_json::Error> {
    serde_json::from_str(include_str!("../../../tools/ask-hearth/holdout.json"))
}

fn score(expected: Option<&str>, answer: Option<&Advice>) -> &'static str {
    let Some(answer) = answer else {
        return "invalid";
    };
    match (expected, answer.folder.as_deref()) {
        (None, None) => "correct_review",
        (None, Some(_)) => "false_suggestion",
        (Some(_), None) => "abstained",
        (Some(a), Some(b)) if a == b => "correct_folder",
        (Some(_), Some(_)) => "wrong_folder",
    }
}

// Measure what the desktop's path checks can do alone. Try every directory
// in the listing, including file parents, without looking at the answer key.
fn paths_only(input: &SetupInput) -> Advice {
    let listing = input.game.replace('\\', "/");
    let folders: BTreeSet<_> = listing
        .lines()
        .filter_map(|line| line.trim().rsplit_once('/').map(|(dir, _)| dir))
        .collect();
    let mut matches = folders.into_iter().filter_map(|folder| {
        let answer = Advice {
            decision: Decision::Suggest,
            folder: Some(folder.into()),
            reason: String::new(),
        }
        .checked(input);
        answer.folder.as_ref()?;
        Some(answer)
    });
    if let Some(answer) = matches.next()
        && matches.next().is_none()
    {
        return answer;
    }
    Advice {
        decision: Decision::Review,
        folder: None,
        reason: "No unique match".into(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fresh = std::env::args().skip(1).any(|arg| arg == "--holdout");
    let cases = if fresh { holdout()? } else { cases()? };
    let model = LocalModel::experiment().await?;
    let mut totals = BTreeMap::new();
    let mut results = Vec::new();
    for case in cases {
        let start = Instant::now();
        let advice = match model.setup(&case.input).await {
            Ok(advice) => Some(advice),
            Err(Error::Invalid) => None,
            Err(e) => return Err(e.into()),
        };
        let elapsed = start.elapsed().as_millis();
        let raw = score(case.expected.as_deref(), advice.as_ref());
        let prediction = json!(advice);
        let checked = advice.map(|a| a.checked(&case.input));
        let shown = score(case.expected.as_deref(), checked.as_ref());
        let control = paths_only(&case.input);
        let paths = score(case.expected.as_deref(), Some(&control));
        for (stage, outcome) in [("model", raw), ("displayed", shown), ("paths_only", paths)] {
            let group: &mut BTreeMap<_, usize> = totals.entry(stage).or_default();
            *group.entry(outcome).or_default() += 1;
        }
        eprintln!("{}: {raw} -> {shown} ({elapsed} ms)", case.id);
        results.push(json!({
            "id": case.id, "group":case.group, "expected":case.expected,
            "answer":prediction, "model":raw, "displayed":shown, "ms":elapsed,
            "paths_folder": control.folder, "paths_only":paths
        }));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "suite":if fresh {"holdout"} else {"original"},
            "model":MODEL,"digest":DIGEST,"totals":totals,"results":results
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn control_uses_unique_paths_without_install_notes() {
        let mut input = SetupInput {
            game: "Game.exe\nData/\nMods/one.pack\nMods/two.pack".into(),
            archive: "new.pack".into(),
            instructions: "Use Data".into(),
        };
        assert_eq!(paths_only(&input).folder.as_deref(), Some("Mods"));
        input.game.push_str("\nData/three.pack");
        assert_eq!(paths_only(&input).folder, None);
    }

    #[test]
    fn fixtures_are_distinct_and_positive_targets_are_listed() {
        let cases = cases().unwrap();
        let mut ids = HashSet::new();
        let mut listings = HashSet::new();
        assert_eq!(cases.iter().filter(|c| c.group == "basic").count(), 16);
        assert_eq!(cases.iter().filter(|c| c.expected.is_none()).count(), 16);
        let fresh = holdout().unwrap();
        assert_eq!(fresh.len(), 48);
        assert_eq!(fresh.iter().filter(|c| c.expected.is_none()).count(), 16);
        for case in cases.into_iter().chain(fresh) {
            assert!(ids.insert(case.id.clone()));
            assert!(listings.insert(case.input.game.clone()));
            if let Some(folder) = case.expected {
                assert!(
                    case.input
                        .game
                        .lines()
                        .any(|line| line == format!("{folder}/"))
                );
            }
        }
    }

    #[test]
    fn invalid_or_incorrect_is_never_a_correct_review() {
        let answer = Advice {
            decision: Decision::Suggest,
            folder: Some("Mods".into()),
            reason: "Folder present".into(),
        };
        assert_eq!(score(None, None), "invalid");
        assert_eq!(score(None, Some(&answer)), "false_suggestion");
        assert_eq!(score(Some("mods"), Some(&answer)), "wrong_folder");
        assert_eq!(score(Some("Mods"), Some(&answer)), "correct_folder");
        let review = Advice {
            decision: Decision::Review,
            folder: None,
            reason: "Ambiguous".into(),
        };
        assert_eq!(score(Some("Mods"), Some(&review)), "abstained");
        assert_eq!(score(None, Some(&review)), "correct_review");
    }
}
