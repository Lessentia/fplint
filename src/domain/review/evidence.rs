//! Keep observed executions independent of the causal judgement and policy.
use super::{
    array, object, quote, CounterfactualEvidence, CounterfactualKind, SingleRunOutcome, Syntax,
};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observation {
    pub package: String,
    pub target_kind: String,
    pub target: String,
    pub discovery: &'static str,
    pub original: &'static str,
    pub base: Vec<&'static str>,
    pub candidate: Vec<&'static str>,
    pub base_reason: &'static str,
}

impl CounterfactualEvidence {
    pub fn unexecuted(file: &str, name: Option<&str>, sha: &str, why: &str) -> Self {
        Self {
            source_file: file.into(),
            test_name: name.unwrap_or("<macro>").into(),
            base_sha: sha.into(),
            kind: CounterfactualKind::Inconclusive,
            location: None,
            detail: why.into(),
            runs: "not resolved".into(),
            observation: Observation {
                discovery: if name.is_some() { "source" } else { "macro" },
                original: "unknown",
                base_reason: "not-run",
                ..Observation::default()
            },
        }
    }
}

fn state(outcome: &SingleRunOutcome) -> &'static str {
    use SingleRunOutcome::*;
    match outcome {
        Passed => "passed",
        Aborted(_) => "harness-error",
        AssertionFailure { .. } | ProdPanic { .. } | HarnessFailure { .. } => "failed",
        CompileError(_) => "build-failed",
        TimedOut => "timeout",
        Inconclusive(s) if s.ends_with(" is ignored") => "ignored",
        Inconclusive(s) if s.contains("0 matching tests") => "missing",
        Inconclusive(_) => "inconclusive",
    }
}

// run_twice doesn't retry build errors, timeouts or unexecuted tests.
fn observed(pair: &[SingleRunOutcome; 2]) -> Vec<&'static str> {
    let first = state(&pair[0]);
    if matches!(first, "passed" | "failed" | "harness-error") {
        vec![first, state(&pair[1])]
    } else {
        vec![first]
    }
}

impl Observation {
    pub(super) fn from_runs(
        base: &[SingleRunOutcome; 2],
        candidate: &[SingleRunOutcome; 2],
    ) -> Self {
        let base_reason = match &base[0] {
            SingleRunOutcome::AssertionFailure { .. } => "assertion",
            SingleRunOutcome::ProdPanic { .. } => "production-panic",
            SingleRunOutcome::HarnessFailure { .. } => "harness-or-unknown",
            other @ (SingleRunOutcome::Passed
            | SingleRunOutcome::Aborted(_)
            | SingleRunOutcome::CompileError(_)
            | SingleRunOutcome::TimedOut
            | SingleRunOutcome::Inconclusive(_)) => state(other),
        };
        Self {
            discovery: "source",
            original: "not-requested",
            base: observed(base),
            candidate: observed(candidate),
            base_reason: if super::same_observation(&base[0], &base[1]) {
                base_reason
            } else {
                "unstable"
            },
            ..Self::default()
        }
    }

    pub(super) fn compact(&self) -> String {
        if self.base == ["failed", "failed"] && self.candidate == ["passed", "passed"] {
            return format!(
                " | base failed 2/2, candidate passed 2/2, {}",
                self.base_reason
            );
        }
        String::new()
    }

    pub(super) fn json(&self) -> String {
        object!(
            package => quote(&self.package),
            target_kind => quote(&self.target_kind),
            target => quote(&self.target),
            discovery => quote(self.discovery),
            original => quote(self.original),
            base => array(&self.base, |s| quote(s)),
            candidate => array(&self.candidate, |s| quote(s)),
            base_reason => quote(self.base_reason)
        )
    }
}

// rustc reports one-based character columns. Never search a whole line for "assert".
fn token_at(src: &str, syntax: &Syntax, line: usize, column: usize) -> Option<usize> {
    let start = src
        .split_inclusive('\n')
        .take(line.checked_sub(1)?)
        .map(str::len)
        .sum::<usize>();
    let (offset, _) = src
        .get(start..)?
        .lines()
        .next()?
        .char_indices()
        .nth(column.checked_sub(1)?)?;
    syntax
        .tokens
        .binary_search_by_key(&(start + offset), |t| t.start)
        .ok()
}

fn assertion_args(s: &Syntax, site: usize) -> Option<usize> {
    // rustc points at the start of the path, including any leading "::".
    let absolute = s.text(site) == ":" && s.text(site + 1) == ":";
    let start = if absolute { site + 2 } else { site };
    let qualified = matches!(s.text(start), "core" | "std")
        && s.text(start + 1) == ":"
        && s.text(start + 2) == ":";
    let i = if qualified { start + 3 } else { site };
    let word = s.text(i);
    (s.text(i + 1) == "!"
        && matches!(
            word,
            "assert"
                | "assert_eq"
                | "assert_ne"
                | "debug_assert"
                | "debug_assert_eq"
                | "debug_assert_ne"
        )
        && (qualified
            || !s
                .tokens
                .windows(3)
                .any(|w| w[0].text == "macro_rules" && w[1].text == "!" && w[2].text == word)))
    .then_some(i + 2)
}

// rustc may point at the invocation. Limit inference to an unambiguous local
// generator whose only test statement is the assertion.
fn generated_assert(s: &Syntax, site: usize, local: &str) -> Option<()> {
    let end = s.mate(site + 2)?;
    let mut defs = (0..site).filter(|&i| {
        s.text(i) == "macro_rules"
            && s.text(i + 1) == "!"
            && s.text(i + 2) == s.text(site)
            && s.modules
                .iter()
                .all(|(_, span)| !span.contains(&i) || span.contains(&site))
    });
    let start = defs.next()? + 3;
    let close = s.mate(start)?;
    if defs.next().is_some() || close >= site || s.text(site + 1) != "!" {
        return None;
    }
    let mut tests = (start..close).filter(|&i| s.text(i) == "test" && s.text(i + 1) == "]");
    let mut function = tests.next()? + 2;
    function += usize::from(s.text(function) == "pub");
    if s.text(function) != "fn" {
        return None;
    }
    let ident = function + 1;
    if tests.next().is_some()
        || !(s.text(ident) == local
            || (s.text(ident) == "$" && (site + 3..end).any(|i| s.text(i) == local)))
    {
        return None;
    }
    let body = (ident..close).find(|&i| s.text(i) == "{")?;
    let call_end = s.mate(assertion_args(s, body + 1)?)?;
    let body_end = s.mate(body)?;
    // A tracked callee can report its own panic at the invocation site.
    let tracked: BTreeSet<_> = s
        .functions
        .iter()
        .filter(|f| (f.start..f.body.start).any(|i| s.text(i) == "track_caller"))
        .map(|f| f.name.as_str())
        .collect();
    (call_end + 1 + usize::from(s.text(call_end + 1) == ";") == body_end
        && (start..close).chain(site..end).all(|i| {
            s.text(i - 1) == "$"
                || (!matches!(
                    s.text(i),
                    "panic" | "expect" | "expect_err" | "unwrap" | "unwrap_err"
                ) && !tracked.contains(s.text(i)))
        }))
    .then_some(())
}

/// A custom message needs an assertion in the named test. For ordinary helper
/// functions require both a standard assertion message and an assertion site.
pub fn refine_failure(
    result: &mut SingleRunOutcome,
    src: &str,
    owner: Option<&str>,
    line: usize,
    col: usize,
) {
    use SingleRunOutcome::{AssertionFailure, HarnessFailure};
    let (location, detail) = match result {
        AssertionFailure { location, detail } | HarnessFailure { location, detail } => {
            (location, detail)
        }
        SingleRunOutcome::Passed
        | SingleRunOutcome::Aborted(_)
        | SingleRunOutcome::ProdPanic { .. }
        | SingleRunOutcome::CompileError(_)
        | SingleRunOutcome::TimedOut
        | SingleRunOutcome::Inconclusive(_) => return,
    };
    let s = Syntax::new(src);
    let Some(i) = token_at(src, &s, line, col) else {
        return;
    };
    let local = owner.and_then(|name| {
        let (module, leaf) = name.rsplit_once("::").unwrap_or(("", name));
        (module_at(&s, i) == module).then_some(leaf)
    });
    let standard = super::is_assertion_message(detail);
    let mut enclosing = s.functions.iter().filter(|f| f.body.contains(&i));
    // A nested helper inside another #[test] must not bypass the identity check.
    let verified = if let Some(test) = enclosing.clone().find(|f| f.harness_test) {
        local == Some(test.name.as_str()) && assertion_args(&s, i).is_some()
    } else if enclosing.next().is_some() {
        standard && assertion_args(&s, i).is_some()
    } else {
        standard && local.is_some_and(|leaf| generated_assert(&s, i, leaf).is_some())
    };
    if verified {
        *result = AssertionFailure {
            location: location.clone(),
            detail: detail.clone(),
        };
    }
}

fn module_at(s: &Syntax, token: usize) -> String {
    s.modules
        .iter()
        .filter(|(_, span)| span.contains(&token))
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join("::")
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct MacroChange {
    pub module: String,
    pub invocation: String,
    pub tokens: Vec<String>,
    definition: bool,
}

// Only inspect item-level macro trees, never strings or ordinary calls inside functions.
// For mixed files only items already transplanted onto the base can supply evidence.
fn items(source: &str, whole: bool) -> Vec<MacroChange> {
    let s = Syntax::new(source);
    let mut found = Vec::new();
    let mut i = 0;
    let mut item_start = 0;
    while i < s.tokens.len() {
        if s.text(i) == "#" {
            let open = i + 1 + usize::from(s.text(i + 1) == "!");
            if s.text(open) == "[" {
                if let Some(end) = s.mate(open) {
                    i = end + 1;
                    item_start = i;
                    continue;
                }
            }
        }
        // Descend into module bodies only. Other balanced trees contain
        // expressions, signatures, fields or function bodies, not test items.
        if matches!(s.text(i), "(" | "[" | "{") {
            if s.text(i) == "{" && s.modules.iter().any(|(_, span)| span.start == i) {
                item_start = i + 1;
            } else if let Some(end) = s.mate(i) {
                if s.text(i) == "{" {
                    item_start = end + 1;
                }
                i = end + 1;
                continue;
            }
        }
        if matches!(s.text(i), ";" | "}") {
            item_start = i + 1;
        }
        let bang = i;
        i += 1;
        if bang == 0 || s.text(bang) != "!" {
            continue;
        }
        // Only a path may precede an item macro. In particular, exclude
        // const/static initializers and a never type in an impl header.
        let mut start = bang - 1;
        while start >= item_start + 3 && s.text(start - 1) == ":" && s.text(start - 2) == ":" {
            start -= 3;
        }
        if start != item_start
            && !(start == item_start + 2
                && s.text(item_start) == ":"
                && s.text(item_start + 1) == ":")
        {
            continue;
        }
        let definition = s.text(bang - 1) == "macro_rules";
        let open = bang + 1 + usize::from(definition);
        let Some(end) = s.mate(open).filter(|&end| end > open) else {
            continue;
        };
        i = end + 1;
        item_start = i;
        if !(whole || s.test_crate || s.test_items.iter().any(|r| r.contains(&bang))) {
            continue;
        }
        let invocation = s.text(if definition { bang + 1 } else { bang - 1 });
        if !definition && matches!(invocation, "thread_local" | "lazy_static" | "bitflags") {
            continue;
        }
        if !invocation.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            continue;
        }
        found.push(MacroChange {
            module: module_at(&s, bang),
            definition,
            invocation: invocation.into(),
            tokens: s.spell(open + 1..end),
        });
    }
    found
}

pub fn macro_changes(old: &str, overlay: &str, whole: bool) -> Vec<MacroChange> {
    let previous: BTreeSet<_> = items(old, whole).into_iter().collect();
    let current = items(overlay, whole);
    let changed_definitions: BTreeSet<_> = current
        .iter()
        .filter(|m| m.definition && !previous.contains(m))
        .map(|m| m.invocation.clone())
        .collect();
    current
        .into_iter()
        .filter(|m| {
            !m.definition && (changed_definitions.contains(&m.invocation) || !previous.contains(m))
        })
        .collect()
}
