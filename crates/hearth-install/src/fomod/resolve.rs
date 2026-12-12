use super::*;
use crate::{InstallError, InstallPlan, PlannedFile, paths};
use hearth_core::DeployTarget;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

#[derive(Default)]
struct WizardState {
    visible: Vec<usize>,
    selections: Selections,
    flags: BTreeMap<String, String>,
}

struct Environment<'a> {
    installed: HashSet<String>,
    active: HashSet<String>,
    game_version: Option<&'a str>,
    script_extender_version: Option<&'a str>,
}

impl<'a> From<&'a FomodEnv> for Environment<'a> {
    fn from(env: &'a FomodEnv) -> Self {
        Self {
            installed: env
                .installed_files
                .iter()
                .map(|path| path_key(path))
                .collect(),
            active: env
                .active_plugins
                .iter()
                .map(|path| path_key(path))
                .collect(),
            game_version: env.game_version.as_deref(),
            script_extender_version: env.script_extender_version.as_deref(),
        }
    }
}

fn path_key(path: &str) -> String {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
        .to_lowercase()
}

fn matches(deps: &Dependencies, env: &Environment<'_>, flags: &BTreeMap<String, String>) -> bool {
    let mut conditions = deps.conditions.iter().map(|condition| match condition {
        Dependency::File { file, state } => {
            let key = path_key(file);
            let actual = if env.active.contains(&key) {
                FileState::Active
            } else if env.installed.contains(&key) {
                FileState::Inactive
            } else {
                FileState::Missing
            };
            actual == *state
        }
        Dependency::Flag { flag, value } => flags.get(flag).map_or("", String::as_str) == value,
        Dependency::Game { version } => env
            .game_version
            .is_some_and(|game| version_at_least(game, version)),
        Dependency::Fomm { .. } => true,
        Dependency::ScriptExtender { version, .. } => env
            .script_extender_version
            .is_none_or(|actual| version_at_least(actual, version)),
        Dependency::Composite { dependencies } => matches(dependencies, env, flags),
    });
    match deps.operator {
        Operator::And => conditions.all(|matched| matched),
        Operator::Or => conditions.any(|matched| matched),
    }
}

fn version_at_least(actual: &str, minimum: &str) -> bool {
    fn numbers(text: &str) -> Option<Vec<u64>> {
        text.trim()
            .split('.')
            .map(|part| part.parse().ok())
            .collect()
    }
    let (Some(mut actual), Some(mut minimum)) = (numbers(actual), numbers(minimum)) else {
        return false;
    };
    let length = actual.len().max(minimum.len());
    actual.resize(length, 0);
    minimum.resize(length, 0);
    actual >= minimum
}

fn descriptor_type(
    plugin: &Plugin,
    env: &Environment<'_>,
    flags: &BTreeMap<String, String>,
) -> PluginType {
    let descriptor = &plugin.type_descriptor;
    descriptor
        .patterns
        .iter()
        .find(|pattern| matches(&pattern.dependencies, env, flags))
        .map_or(descriptor.default_type, |pattern| pattern.plugin_type)
}

fn walk(
    cfg: &ModuleConfig,
    env: &Environment<'_>,
    mut choose: impl FnMut(usize, usize, &Group, &[PluginType]) -> BTreeSet<usize>,
) -> WizardState {
    let mut state = WizardState::default();
    for (step_idx, step) in cfg.steps.iter().enumerate() {
        if step
            .visible
            .as_ref()
            .is_some_and(|deps| !matches(deps, env, &state.flags))
        {
            continue;
        }
        state.visible.push(step_idx);
        for (group_idx, group) in step.groups.iter().enumerate() {
            let types: Vec<_> = group
                .plugins
                .iter()
                .map(|plugin| descriptor_type(plugin, env, &state.flags))
                .collect();
            let mut chosen = choose(step_idx, group_idx, group, &types);
            chosen.retain(|index| {
                types
                    .get(*index)
                    .is_some_and(|kind| *kind != PluginType::NotUsable)
            });
            for index in &chosen {
                for flag in &group.plugins[*index].condition_flags {
                    state.flags.insert(flag.name.clone(), flag.value.clone());
                }
            }
            state.selections.set(step_idx, group_idx, chosen);
        }
    }
    state
}

/// Checks whether the installer can be used in the supplied game environment.
pub fn module_dependencies_met(cfg: &ModuleConfig, env: &FomodEnv) -> bool {
    dependencies_met(cfg, &Environment::from(env))
}

fn dependencies_met(cfg: &ModuleConfig, env: &Environment<'_>) -> bool {
    cfg.module_dependencies
        .as_ref()
        .is_none_or(|deps| matches(deps, env, &BTreeMap::new()))
}

pub fn visible_steps(cfg: &ModuleConfig, sel: &Selections, env: &FomodEnv) -> Vec<usize> {
    walk(cfg, &Environment::from(env), |step, group, _, _| {
        sel.group(step, group).cloned().unwrap_or_default()
    })
    .visible
}

/// Returns the type shown by the wizard for a plugin on a visible step.
pub fn plugin_type(
    cfg: &ModuleConfig,
    sel: &Selections,
    env: &FomodEnv,
    step: usize,
    group: usize,
    plugin: usize,
) -> Option<PluginType> {
    let mut result = None;
    walk(
        cfg,
        &Environment::from(env),
        |step_idx, group_idx, _, types| {
            if (step_idx, group_idx) == (step, group) {
                result = types.get(plugin).copied();
            }
            sel.group(step_idx, group_idx).cloned().unwrap_or_default()
        },
    );
    result
}

pub fn default_selections(cfg: &ModuleConfig, env: &FomodEnv) -> Selections {
    walk(cfg, &Environment::from(env), |_, _, group, types| {
        default_group(group.kind, types)
    })
    .selections
}

fn default_group(group: GroupType, types: &[PluginType]) -> BTreeSet<usize> {
    if group == GroupType::SelectAll {
        return usable_indices(types).collect();
    }
    let of_type = |kind| {
        types
            .iter()
            .enumerate()
            .filter_map(move |(i, &candidate)| (candidate == kind).then_some(i))
    };
    let mut selections: BTreeSet<_> = of_type(PluginType::Required).collect();
    if matches!(
        group,
        GroupType::SelectExactlyOne | GroupType::SelectAtMostOne
    ) {
        if selections.is_empty() {
            selections.extend(of_type(PluginType::Recommended).take(1));
        }
    } else {
        selections.extend(of_type(PluginType::Recommended));
    }
    if selections.is_empty()
        && matches!(
            group,
            GroupType::SelectExactlyOne | GroupType::SelectAtLeastOne
        )
    {
        selections.extend(types.iter().position(|&kind| kind != PluginType::NotUsable));
    }
    selections
}

fn usable_indices(types: &[PluginType]) -> impl Iterator<Item = usize> + '_ {
    types
        .iter()
        .enumerate()
        .filter_map(|(i, &kind)| (kind != PluginType::NotUsable).then_some(i))
}

/// Without an environment, only a plugin that no pattern can make unusable is
/// known to be usable.
fn always_usable(plugin: &Plugin) -> bool {
    let descriptor = &plugin.type_descriptor;
    descriptor.default_type != PluginType::NotUsable
        && descriptor
            .patterns
            .iter()
            .all(|pattern| pattern.plugin_type != PluginType::NotUsable)
}

/// Checks indices and group cardinality without a game environment. Conditional
/// steps with no selections are checked by resolve once their visibility is known.
pub fn validate(cfg: &ModuleConfig, sel: &Selections) -> Vec<String> {
    let mut errors = validate_indices(cfg, sel);
    for (step_idx, step) in cfg.steps.iter().enumerate() {
        for (group_idx, group) in step.groups.iter().enumerate() {
            let chosen = sel.group(step_idx, group_idx);
            if step.visible.is_none() || chosen.is_some() {
                let empty = BTreeSet::new();
                check_count(
                    step,
                    group,
                    chosen.unwrap_or(&empty),
                    |i| always_usable(&group.plugins[i]),
                    &mut errors,
                );
            }
        }
    }
    errors
}

fn validate_indices(cfg: &ModuleConfig, sel: &Selections) -> Vec<String> {
    let mut errors = Vec::new();
    for (&step_idx, groups) in &sel.0 {
        let Some(step) = cfg.steps.get(step_idx) else {
            errors.push(format!("unknown step {step_idx}"));
            continue;
        };
        for (&group_idx, plugins) in groups {
            let Some(group) = step.groups.get(group_idx) else {
                errors.push(format!("unknown group {group_idx} in step {:?}", step.name));
                continue;
            };
            for &plugin in plugins {
                if plugin >= group.plugins.len() {
                    errors.push(format!("unknown plugin {plugin} in group {:?}", group.name));
                }
            }
        }
    }
    errors
}

/// `usable` says which options a SelectAll group requires. Unusable options
/// can't be selected, so requiring them would leave the locked group unfinishable.
fn check_count(
    step: &Step,
    group: &Group,
    chosen: &BTreeSet<usize>,
    usable: impl Fn(usize) -> bool,
    errors: &mut Vec<String>,
) {
    let count = chosen.iter().filter(|&&i| i < group.plugins.len()).count();
    let rule = match group.kind {
        GroupType::SelectExactlyOne => (count != 1).then_some("requires exactly one selection"),
        GroupType::SelectAtMostOne => (count > 1).then_some("allows at most one selection"),
        GroupType::SelectAtLeastOne => (count == 0).then_some("requires at least one selection"),
        GroupType::SelectAll => (0..group.plugins.len())
            .any(|i| usable(i) && !chosen.contains(&i))
            .then_some("requires all options"),
        GroupType::SelectAny => None,
    };
    if let Some(rule) = rule {
        errors.push(format!("{:?} / {:?} {rule}", step.name, group.name));
    }
}

pub fn resolve(
    cfg: &ModuleConfig,
    base: &Path,
    sel: &Selections,
    env: &FomodEnv,
) -> Result<InstallPlan, InstallError> {
    let env = Environment::from(env);
    if !dependencies_met(cfg, &env) {
        return Err(InstallError::UnmetDependencies);
    }
    let mut errors = validate_indices(cfg, sel);
    let state = walk(cfg, &env, |step, group_idx, group, types| {
        let chosen = sel.group(step, group_idx).cloned().unwrap_or_default();
        check_count(
            &cfg.steps[step],
            group,
            &chosen,
            |i| types[i] != PluginType::NotUsable,
            &mut errors,
        );
        for (idx, kind) in types.iter().enumerate() {
            let name = &group.plugins[idx].name;
            match kind {
                PluginType::Required if !chosen.contains(&idx) => {
                    errors.push(format!("{name:?} is required"))
                }
                // Players can't change a SelectAll group, and Vortex pre-selects
                // every option in one, so walk drops the unusable ones instead.
                PluginType::NotUsable
                    if chosen.contains(&idx) && group.kind != GroupType::SelectAll =>
                {
                    errors.push(format!("{name:?} is unusable"))
                }
                _ => {}
            }
        }
        chosen
    });
    if !errors.is_empty() {
        return Err(InstallError::InvalidSelections(errors.join(", ")));
    }

    let base = fs::canonicalize(base).map_err(|e| InstallError::io(base, e))?;
    let mut files = BTreeMap::new();
    for rule in &cfg.required_install_files {
        expand(&base, rule, &mut files)?;
    }
    for (step_idx, step) in cfg.steps.iter().enumerate() {
        for (group_idx, group) in step.groups.iter().enumerate() {
            let selections = state.selections.group(step_idx, group_idx);
            for (plugin_idx, plugin) in group.plugins.iter().enumerate() {
                let selected = selections.is_some_and(|selected| selected.contains(&plugin_idx));
                let usable = descriptor_type(plugin, &env, &state.flags) != PluginType::NotUsable;
                for rule in &plugin.files {
                    if selected || rule.always_install || (rule.install_if_usable && usable) {
                        expand(&base, rule, &mut files)?;
                    }
                }
            }
        }
    }
    for pattern in &cfg.conditional_file_installs {
        if matches(&pattern.dependencies, &env, &state.flags) {
            for rule in &pattern.files {
                expand(&base, rule, &mut files)?;
            }
        }
    }
    Ok(InstallPlan {
        files: files.into_values().map(|(_, file)| file).collect(),
        target: DeployTarget::ModDir,
    })
}

fn expand(
    base: &Path,
    rule: &FileRule,
    plan: &mut BTreeMap<String, (i64, PlannedFile)>,
) -> Result<(), InstallError> {
    let source = match rule.kind {
        FileKind::File => paths::relative(&rule.source)?,
        FileKind::Folder => paths::relative_or_empty(&rule.source)?,
    };
    let src = paths::find(base, &source)?;
    let raw_dest = rule.destination.as_deref().unwrap_or(&source);
    let mut dest = paths::relative_or_empty(raw_dest)?;
    let meta = fs::symlink_metadata(&src).map_err(|e| InstallError::io(&src, e))?;
    if paths::is_link(&meta) {
        return Err(InstallError::UnsafePath(src));
    }
    match rule.kind {
        FileKind::File if meta.is_file() => {
            if dest.is_empty() || raw_dest.ends_with(['/', '\\']) {
                let name = source.rsplit('/').next().unwrap_or(&source);
                dest = paths::join(&dest, name);
            }
            insert(plan, PlannedFile { src, dst: dest }, rule.priority);
        }
        FileKind::Folder if meta.is_dir() => {
            for mut file in paths::files(&src)? {
                file.dst = paths::join(&dest, &file.dst);
                insert(plan, file, rule.priority);
            }
        }
        _ => {
            return Err(InstallError::io(
                src,
                io::Error::new(
                    ErrorKind::InvalidData,
                    "source type does not match FOMOD rule",
                ),
            ));
        }
    }
    Ok(())
}

fn insert(plan: &mut BTreeMap<String, (i64, PlannedFile)>, file: PlannedFile, priority: i64) {
    let key = file.dst.to_lowercase();
    // Later rules in wizard order win ties.
    if plan
        .get(&key)
        .is_none_or(|(previous, _)| priority >= *previous)
    {
        plan.insert(key, (priority, file));
    }
}
