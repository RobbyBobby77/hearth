//! Explicit, offline experiment. No model is downloaded by the runner.
//! Only the input reaches the model. Each case starts a fresh conversation.
use hearth_assistant::{Advice, DIGEST, Error, LocalModel, MODEL, SetupInput};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cases = cases()?;
    let model = LocalModel::connect().await?;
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
        for (stage, outcome) in [("model", raw), ("displayed", shown)] {
            let group: &mut BTreeMap<_, usize> = totals.entry(stage).or_default();
            *group.entry(outcome).or_default() += 1;
        }
        eprintln!("{}: {raw} -> {shown} ({elapsed} ms)", case.id);
        results.push(json!({
            "id": case.id, "group":case.group, "expected":case.expected,
            "answer":prediction, "model":raw, "displayed":shown, "ms":elapsed
        }));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "model":MODEL,"digest":DIGEST,"totals":totals,"results":results
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_assistant::Decision;
    use std::collections::HashSet;

    #[test]
    fn fixtures_are_distinct_and_positive_targets_are_listed() {
        let cases = cases().unwrap();
        let mut ids = HashSet::new();
        let mut listings = HashSet::new();
        assert_eq!(cases.iter().filter(|c| c.group == "basic").count(), 16);
        assert_eq!(cases.iter().filter(|c| c.expected.is_none()).count(), 16);
        for case in cases {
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
