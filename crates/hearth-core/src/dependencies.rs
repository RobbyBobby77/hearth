//! Stable dependency order with case-insensitive game identifiers.
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Problem {
    #[error("Duplicate ID {0}")]
    Duplicate(String),
    #[error("{0} requires {1}")]
    Missing(String, String),
    #[error("Dependency loop affecting {0}")]
    Cycle(String),
}

pub fn ordered(rows: &[(&str, &[String])]) -> Result<Vec<String>, Problem> {
    let mut ids = HashMap::new();
    for (i, (id, _)) in rows.iter().enumerate() {
        if ids.insert(id.to_ascii_lowercase(), i).is_some() {
            return Err(Problem::Duplicate((*id).into()));
        }
    }
    let mut children = vec![Vec::new(); rows.len()];
    let mut remaining = vec![0; rows.len()];
    let mut ready = BTreeSet::new();
    for (i, &(id, needs)) in rows.iter().enumerate() {
        for need in needs {
            let Some(&parent) = ids.get(&need.to_ascii_lowercase()) else {
                return Err(Problem::Missing(id.into(), need.clone()));
            };
            children[parent].push(i);
        }
        remaining[i] = needs.len();
        if needs.is_empty() {
            ready.insert(i);
        }
    }
    let mut sorted = Vec::new();
    while let Some(i) = ready.pop_first() {
        sorted.push(rows[i].0.to_owned());
        for &child in &children[i] {
            remaining[child] -= 1;
            if remaining[child] == 0 {
                ready.insert(child);
            }
        }
    }
    if let Some(i) = remaining.iter().position(|&count| count != 0) {
        return Err(Problem::Cycle(rows[i].0.into()));
    }
    Ok(sorted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordering_errors_are_distinct() {
        assert!(matches!(
            ordered(&[("A", &[]), ("a", &[])]),
            Err(Problem::Duplicate(_))
        ));
        assert!(matches!(
            ordered(&[("A", &["B".into()])]),
            Err(Problem::Missing(..))
        ));
        assert!(matches!(
            ordered(&[("A", &["B".into()]), ("B", &["A".into()])]),
            Err(Problem::Cycle(_))
        ));
        assert_eq!(ordered(&[("B", &[]), ("A", &[])]).unwrap(), ["B", "A"]);
    }
}
