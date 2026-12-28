//! Compare the clean Git base, the grafted base and the candidate only for
//! changed item macros. A previously red neighbour is not new regression evidence.
use super::{
    list_single_binary_tests, review, BTreeMap, BTreeSet, CompiledSnapshot, CounterfactualEvidence,
    CounterfactualKind, RunContext, SingleRunOutcome, TargetPlan, TargetSpec, TargetTests,
    TestBatch,
};

type Inventory = BTreeMap<TargetSpec, BTreeSet<String>>;
type Generated = BTreeMap<(TargetSpec, String), &'static str>;

fn clean_names(
    ctx: &RunContext<'_>,
    target: &TargetSpec,
    plan: &TargetPlan,
) -> Result<BTreeSet<String>, String> {
    // The inventory is cached by target. A helper may be visited before main.rs.
    if let Some(root) = plan.test_roots.get(target) {
        if matches!(ctx.pristine.join(root).try_exists(), Ok(false)) {
            return Ok(BTreeSet::new());
        }
    }
    let cwd = ctx.pristine.join(
        ctx.cand_cwd
            .strip_prefix(ctx.cand_root)
            .map_err(|e| e.to_string())?,
    );
    list_single_binary_tests(ctx.cargo, &cwd, ctx.pristine, ctx.cli, target)
}

fn matches_scope(change: &review::MacroChange, prefix: &str, name: &str, added: bool) -> bool {
    let mut parts = [prefix, change.module.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty());
    let prefix = parts.next().map_or_else(String::new, |p| {
        parts
            .next()
            .map_or_else(|| format!("{p}::"), |m| format!("{p}::{m}::"))
    });
    let Some(local) = name.strip_prefix(&prefix) else {
        return false;
    };
    // Stable names require a link to the invocation, not a suffix match in another module.
    !local.contains("::") && (added || change.tokens.iter().any(|t| t == local))
}

pub(super) fn discover(
    ctx: &RunContext<'_>,
    plan: &TargetPlan,
    candidate: &Inventory,
    overlay: &CompiledSnapshot,
    selected: &mut TargetTests,
    results: &mut Vec<CounterfactualEvidence>,
) -> Result<Generated, String> {
    let mut generated = Generated::new();
    let mut cache = BTreeMap::new();
    for (file, changes) in ctx.macros {
        let mut reason = "no uniquely attributable macro test in the selected targets";
        let mut base_failure = None;
        let mut resolved = BTreeSet::new();
        for (target, prefix) in plan.owners.get(file).into_iter().flatten() {
            let Some(names) = candidate.get(target) else {
                continue;
            };
            if !overlay.test_bins.contains(target) {
                reason = "macro target missing or did not compile on the overlaid base";
                // A file-level row cannot attribute one owner's failure to other targets.
                if plan.owners[file].len() == 1 {
                    base_failure = match overlay
                        .target_errors
                        .get(target)
                        .or(overlay.fallback_error.as_ref())
                    {
                        Some(SingleRunOutcome::CompileError(_)) => Some("build-failed"),
                        Some(SingleRunOutcome::TimedOut) => Some("timeout"),
                        _ => None,
                    };
                }
                continue;
            }
            let pair = cache.entry(target).or_insert_with(|| {
                let base = clean_names(ctx, target, plan)?;
                let graft = list_single_binary_tests(
                    ctx.cargo,
                    ctx.base_cwd,
                    ctx.base_root,
                    ctx.cli,
                    target,
                )?;
                Ok::<_, String>((base, graft))
            });
            let Ok((base, graft)) = pair else {
                reason = "cannot compare original and overlaid test inventories";
                continue;
            };
            for name in names.intersection(graft) {
                let added = !base.contains(name);
                let matched: Vec<_> = changes
                    .iter()
                    .enumerate()
                    .filter(|(_, change)| {
                        matches_scope(change, prefix, name, added && changes.len() == 1)
                    })
                    .map(|(i, _)| i)
                    .collect();
                if matched.len() != 1 || selected.get(target).is_some_and(|v| v.contains_key(name))
                {
                    continue;
                }
                resolved.extend(matched);
                generated.insert(
                    (target.clone(), name.clone()),
                    if added { "absent" } else { "present" },
                );
                selected
                    .entry(target.clone())
                    .or_default()
                    .insert(name.clone(), file.clone());
            }
        }
        if resolved.len() != changes.len() {
            let mut row = CounterfactualEvidence::unexecuted(file, None, ctx.base_sha, reason);
            if let Some(failure) = base_failure {
                row.observation.base.push(failure);
                row.observation.base_reason = failure;
            }
            results.push(row);
        }
    }
    Ok(generated)
}

pub(super) fn validate(
    ctx: &RunContext<'_>,
    target: &TargetSpec,
    original: &'static str,
    ev: &mut CounterfactualEvidence,
) -> Result<(), String> {
    ev.observation.discovery = "macro";
    ev.observation.original = original;
    if original != "present" || !ev.kind.is_confirmed_regression() {
        return Ok(());
    }
    let cwd = ctx.pristine.join(
        ctx.cand_cwd
            .strip_prefix(ctx.cand_root)
            .map_err(|e| e.to_string())?,
    );
    let batch = TestBatch {
        cargo: ctx.cargo,
        cwd: &cwd,
        root: ctx.pristine,
        cli: ctx.cli,
        target,
        prod_files: ctx.base_prod_files,
        test_lines: ctx.base_test_lines,
    };
    let previous = batch.run_twice(std::slice::from_ref(&ev.test_name))?;
    if matches!(
        previous.get(&ev.test_name),
        Some([SingleRunOutcome::Passed, SingleRunOutcome::Passed])
    ) {
        ev.observation.original = "passed-twice";
    } else {
        ev.kind = CounterfactualKind::Inconclusive;
        ev.observation.original = "not-clean";
        ev.detail
            .push_str(" (same test did not pass twice on the original base)");
    }
    Ok(())
}
