use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::reference::resolve;
use crate::{CollectionError, Manifest, ModKey, RuleKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PlanWarning {
    /// This ordering constraint was omitted to break a cycle.
    ModRuleCycle { before: ModKey, after: ModKey },
}

/// Derives the low-to-high deployment order from the collection's before/after rules.
pub fn order_mods(manifest: &Manifest, keys: &[ModKey]) -> Result<Vec<ModKey>, CollectionError> {
    order_mods_with_warnings(manifest, keys).map(|(order, _)| order)
}

/// Derives deployment order and reports each ordering edge omitted to break a cycle.
pub fn order_mods_with_warnings(
    manifest: &Manifest,
    keys: &[ModKey],
) -> Result<(Vec<ModKey>, Vec<PlanWarning>), CollectionError> {
    let all_keys = manifest.mod_keys();
    let known: HashSet<_> = all_keys.iter().collect();
    let wanted: HashSet<_> = keys.iter().collect();
    if let Some(key) = keys.iter().find(|key| !known.contains(key)) {
        return Err(CollectionError::UnknownModKey { key: key.clone() });
    }
    let selected: Vec<_> = all_keys
        .iter()
        .enumerate()
        .filter_map(|(index, key)| wanted.contains(key).then_some(index))
        .collect();
    Ok(sort(manifest, &all_keys, &selected))
}

pub(crate) fn sort(
    manifest: &Manifest,
    keys: &[ModKey],
    selected: &[usize],
) -> (Vec<ModKey>, Vec<PlanWarning>) {
    let mut remaining: BTreeSet<_> = selected.iter().copied().collect();
    let mut incoming = vec![BTreeSet::new(); keys.len()];
    let mut outgoing = vec![BTreeSet::new(); keys.len()];
    for rule in &manifest.mod_rules {
        if !matches!(rule.kind, RuleKind::Before | RuleKind::After) {
            continue;
        }
        let Some((source, target)) =
            resolve(manifest, &rule.source).zip(resolve(manifest, &rule.reference))
        else {
            continue;
        };
        if remaining.contains(&source) && remaining.contains(&target) {
            let (before, after) = if rule.kind == RuleKind::Before {
                (source, target)
            } else {
                (target, source)
            };
            incoming[after].insert(before);
            outgoing[before].insert(after);
        }
    }

    let mut ready: BTreeSet<_> = remaining
        .iter()
        .copied()
        .filter(|&node| incoming[node].is_empty())
        .collect();
    let mut order = Vec::with_capacity(selected.len());
    let mut warnings = Vec::new();
    while let Some(&first_remaining) = remaining.first() {
        if let Some(node) = ready.pop_first() {
            remaining.remove(&node);
            order.push(keys[node].clone());
            for &dependent in &outgoing[node] {
                incoming[dependent].remove(&node);
                if incoming[dependent].is_empty() {
                    ready.insert(dependent);
                }
            }
        } else {
            let (before, after) = cycle_edge(first_remaining, &incoming);
            incoming[after].remove(&before);
            outgoing[before].remove(&after);
            if incoming[after].is_empty() {
                ready.insert(after);
            }
            warnings.push(PlanWarning::ModRuleCycle {
                before: keys[before].clone(),
                after: keys[after].clone(),
            });
        }
    }
    (order, warnings)
}

fn cycle_edge(start: usize, incoming: &[BTreeSet<usize>]) -> (usize, usize) {
    let mut path = Vec::new();
    let mut seen = HashMap::new();
    let mut node = start;
    loop {
        if let Some(cycle_start) = seen.insert(node, path.len()) {
            // Only drop an edge on the cycle, preserving rules for downstream mods.
            let (offset, &after) = path[cycle_start..]
                .iter()
                .enumerate()
                .min_by_key(|&(_, member)| member)
                .expect("a repeated node closes a cycle");
            let before = path.get(cycle_start + offset + 1).copied().unwrap_or(node);
            return (before, after);
        }
        path.push(node);
        node = *incoming[node]
            .first()
            .expect("every remaining mod has an incoming edge");
    }
}
