//! Shared token-stream bracket matching and production-code filtering for `rules`.

use crate::domain::lexer::{lex_full, Comment, Token};
use std::collections::BTreeSet;

pub(crate) fn is_path_sep<S: AsRef<str>>(tokens: &[Token<S>], at: usize) -> bool {
    let colon = |index: usize| tokens.get(index).is_some_and(|t| t.is_punct(':'));
    colon(at) && colon(at + 1)
}

/// Индекс скобки, закрывающей ту, что стоит на позиции `open`. Для `<` стрелки `->` и `=>` не считаются.
pub(crate) fn matching_close<S: AsRef<str>>(tokens: &[Token<S>], open: usize) -> usize {
    tokens.get(open).map_or(open, |t| {
        open.saturating_add(t.close_distance)
            .min(tokens.len().saturating_sub(1))
    })
}

// Relative distances keep slice-local lookups valid for nested attribute predicates.
pub(crate) fn index_closes<S: AsRef<str>>(tokens: &mut [Token<S>]) {
    let mut stacks: [Vec<usize>; 4] = Default::default();
    for i in 0..tokens.len() {
        let (group, opening) = match tokens[i].punct() {
            Some('(') => (0, true),
            Some(')') => (0, false),
            Some('[') => (1, true),
            Some(']') => (1, false),
            Some('{') => (2, true),
            Some('}') => (2, false),
            Some('<') => (3, true),
            Some('>')
                if i == 0 || !(tokens[i - 1].is_punct('-') || tokens[i - 1].is_punct('=')) =>
            {
                (3, false)
            }
            _ => continue,
        };
        if opening {
            tokens[i].close_distance = tokens.len() - 1 - i;
            stacks[group].push(i);
        } else if let Some(open) = stacks[group].pop() {
            tokens[open].close_distance = i - open;
        }
    }
}

fn test_attribute<S: AsRef<str>>(tokens: &[Token<S>]) -> bool {
    let names: Vec<_> = tokens.iter().filter_map(Token::ident).collect();
    if tokens.len() == 1 {
        return matches!(names.as_slice(), ["test"] | ["rstest"]);
    }
    if tokens.len() == 4 && is_path_sep(tokens, 1) {
        return matches!(
            names.as_slice(),
            ["tokio" | "async_std" | "actix_rt", "test"]
        );
    }
    tokens.first().is_some_and(|t| t.is_ident("cfg"))
        && tokens
            .get(2..tokens.len().saturating_sub(1))
            .is_some_and(requires_test)
}

fn requires_test<S: AsRef<str>>(predicate: &[Token<S>]) -> bool {
    if predicate.len() == 1 {
        return predicate.first().is_some_and(|t| t.is_ident("test"));
    }
    if !predicate.first().is_some_and(|t| t.is_ident("all")) {
        return false;
    }
    let body = predicate
        .get(2..predicate.len().saturating_sub(1))
        .unwrap_or(&[]);
    let mut depth = 0usize;
    let terms = body.split(|t| match t.punct() {
        Some('(') => {
            depth += 1;
            false
        }
        Some(')') => {
            depth = depth.saturating_sub(1);
            false
        }
        Some(',') => depth == 0,
        _ => false,
    });
    terms.into_iter().any(requires_test)
}

/// Remove test items and quoted macro input together with their suppressions.
pub(crate) fn production_code<'a, S: AsRef<str>>(
    mut tokens: Vec<Token<S>>,
    mut comments: Vec<Comment<'a>>,
) -> (Vec<Token<S>>, Vec<Comment<'a>>) {
    index_closes(&mut tokens);
    let mut skip = 0;
    let mut scope_depth = 0usize;
    let mut excluded = Vec::new();
    let mut mask = vec![true; tokens.len()];
    for (i, t) in tokens.iter().enumerate() {
        if i < skip {
            continue;
        }
        let inner = tokens.get(i + 1).is_some_and(|t| t.is_punct('!'));
        let bracket = i + 1 + usize::from(inner);
        if t.is_punct('#') && tokens.get(bracket).is_some_and(|t| t.is_punct('[')) {
            let end = matching_close(&tokens, bracket);
            if test_attribute(tokens.get(bracket + 1..end).unwrap_or(&[])) {
                if inner && scope_depth == 0 {
                    return (Vec::new(), Vec::new());
                }
                skip = if inner {
                    scope_end(&tokens, i)
                } else {
                    item_end(&tokens, end + 1)
                };
            }
        }
        if t.is_ident("stringify")
            && inner
            && tokens
                .get(i + 2)
                .is_some_and(|t| matches!(t.punct(), Some('(' | '[' | '{')))
        {
            skip = matching_close(&tokens, i + 2) + 1;
        }
        if i < skip {
            if let Some(last) = tokens.get(skip - 1) {
                mask[i..skip].fill(false);
                excluded.push(((t.line, t.col), (last.line, last.col)));
            }
        } else if t.is_punct('{') {
            scope_depth += 1;
        } else if t.is_punct('}') {
            scope_depth = scope_depth.saturating_sub(1);
        }
    }
    if excluded.is_empty() {
        return (tokens, comments);
    }
    let mut ranges = excluded.into_iter().peekable();
    comments.retain(|c| {
        let pos = (c.line, c.col);
        while ranges.peek().is_some_and(|(_, end)| *end < pos) {
            ranges.next();
        }
        ranges.peek().is_none_or(|(start, _)| pos < *start)
    });
    let mut keep = mask.into_iter();
    tokens.retain(|_| keep.next().unwrap_or(false));
    index_closes(&mut tokens);
    (tokens, comments)
}

fn scope_end<S: AsRef<str>>(tokens: &[Token<S>], mut i: usize) -> usize {
    while let Some(t) = tokens.get(i) {
        if t.is_punct('}') {
            break;
        }
        if t.is_punct('{') {
            i = matching_close(tokens, i);
        }
        i += 1;
    }
    i
}

pub(crate) fn item_end<S: AsRef<str>>(tokens: &[Token<S>], from: usize) -> usize {
    let mut i = from;
    while let Some(t) = tokens.get(i) {
        match t.punct() {
            Some('{') => return matching_close(tokens, i) + 1,
            Some(';') => return i + 1,
            Some('(' | '[') => i = matching_close(tokens, i) + 1,
            _ => i += 1,
        }
    }
    tokens.len()
}

/// Resolve conventional out-of-line modules gated directly or by an inline ancestor.
pub(crate) fn cfg_test_child_files(sources: &[(String, String)]) -> BTreeSet<String> {
    let mut exact = BTreeSet::new();
    let mut prefixes = Vec::new();
    for (file, src) in sources {
        if !src.contains("mod") || !src.contains("test") {
            continue;
        }
        let mut tokens = lex_full(src).tokens;
        index_closes(&mut tokens);
        let mut base = module_child_base(file);
        let mut parents = Vec::new();
        let mut test_scope = false;
        let mut test_item = false;
        let mut custom_path = false;
        let mut i = 0;
        while let Some(t) = tokens.get(i) {
            if t.is_punct('#') {
                let inner = tokens.get(i + 1).is_some_and(|n| n.is_punct('!'));
                let bracket = i + 1 + usize::from(inner);
                if tokens.get(bracket).is_some_and(|n| n.is_punct('[')) {
                    let end = matching_close(&tokens, bracket);
                    let attr = tokens.get(bracket + 1..end).unwrap_or_default();
                    if inner {
                        test_scope |= test_attribute(attr);
                    } else {
                        test_item |= test_attribute(attr);
                        custom_path |= match attr.first().and_then(Token::ident) {
                            Some("path") => true,
                            Some("cfg_attr") => attr.iter().any(|a| a.is_ident("path")),
                            _ => false,
                        };
                    }
                    i = end + 1;
                    continue;
                }
            }
            if t.is_ident("pub") {
                i += 1;
                if tokens.get(i).is_some_and(|n| n.is_punct('(')) {
                    i = matching_close(&tokens, i) + 1;
                }
                continue;
            }
            let gated = test_scope || test_item;
            let conventional_mod = t.is_ident("mod") && !custom_path;
            test_item = false;
            custom_path = false;
            if conventional_mod {
                if let Some(name) = tokens.get(i + 1).and_then(Token::ident) {
                    match tokens.get(i + 2).and_then(Token::punct) {
                        Some('{') => {
                            parents.push((base.len(), test_scope));
                            push_path_seg(&mut base, name);
                            test_scope = gated;
                            i += 3;
                            continue;
                        }
                        Some(';') if gated => {
                            let mut stem = base.clone();
                            push_path_seg(&mut stem, name);
                            exact.insert(format!("{stem}.rs"));
                            prefixes.push(format!("{stem}/"));
                        }
                        _ => {}
                    }
                }
            } else if t.is_punct('}') {
                if let Some((len, parent_test)) = parents.pop() {
                    base.truncate(len);
                    test_scope = parent_test;
                }
            } else if matches!(t.punct(), Some('(' | '[' | '{')) {
                // Ignore non-module bodies, including quoted macro input.
                i = matching_close(&tokens, i);
            }
            i += 1;
        }
    }
    sources
        .iter()
        .filter(|(file, _)| {
            exact.contains(file) || prefixes.iter().any(|prefix| file.starts_with(prefix))
        })
        .map(|(file, _)| file.clone())
        .collect()
}

fn module_child_base(file: &str) -> String {
    let normalized = file.replace('\\', "/");
    let (dir, fname) = match normalized.rsplit_once('/') {
        Some((d, f)) => (d, f),
        None => ("", normalized.as_str()),
    };
    let stem = fname.strip_suffix(".rs").unwrap_or(fname);
    if matches!(stem, "lib" | "main" | "mod") {
        dir.to_owned()
    } else if dir.is_empty() {
        stem.to_owned()
    } else {
        format!("{dir}/{stem}")
    }
}

fn push_path_seg(base: &mut String, seg: &str) {
    if !base.is_empty() {
        base.push('/');
    }
    base.push_str(seg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_test_child_files_requires_a_conventional_test_only_declaration() {
        let src = r#"
            #[cfg(any(test, unix))] mod shared { mod helper; }
            #[cfg(test)] fn check() {}
            mod live;
            stringify!(#[cfg(test)] mod quoted;);
            mod inline {
                #![cfg(test)]
                #[path = "other.rs"] mod redirected;
                mod child;
            }
            #[cfg(test)] mod gated { mod nested { mod leaf; } mod sibling; }
        "#;
        let mut sources = vec![("lib.rs".into(), src.into())];
        for file in [
            "shared/helper.rs",
            "live.rs",
            "quoted.rs",
            "inline/redirected.rs",
            "inline/child/mod.rs",
            "gated/nested/leaf.rs",
            "gated/sibling.rs",
            "gated.rs",
        ] {
            sources.push((file.into(), String::new()));
        }
        assert_eq!(
            cfg_test_child_files(&sources),
            BTreeSet::from([
                "inline/child/mod.rs".into(),
                "gated/nested/leaf.rs".into(),
                "gated/sibling.rs".into(),
            ])
        );
    }

    #[test]
    fn cfg_test_child_files_inherits_only_within_the_declaring_scope() {
        for (root, base) in [
            ("src/lib.rs", "src"),
            ("src/main.rs", "src"),
            ("src/api.rs", "src/api"),
            ("src/api/mod.rs", "src/api"),
        ] {
            for depth in 0..=6 {
                for gate in 0..=depth {
                    let mut src = String::new();
                    let mut dir = base.to_owned();
                    for level in 0..=depth {
                        if level == gate {
                            src.push_str("#[cfg(all(test, unix))] #[allow(dead_code)] ");
                        }
                        if level < depth {
                            src.push_str(&format!("pub(crate) mod m{level} {{ "));
                            dir.push_str(&format!("/m{level}"));
                        }
                    }
                    src.push_str("mod helper;");
                    src.push_str(&"}".repeat(depth));
                    src.push_str("mod live;");
                    let expected = BTreeSet::from([
                        format!("{dir}/helper.rs"),
                        format!("{dir}/helper/deeper/mod.rs"),
                    ]);
                    let mut sources = vec![
                        (root.to_owned(), src),
                        (format!("{base}/live.rs"), String::new()),
                        (format!("{dir}/helper_extra.rs"), String::new()),
                    ];
                    sources.extend(expected.iter().map(|file| (file.clone(), String::new())));
                    assert_eq!(cfg_test_child_files(&sources), expected, "{sources:?}");
                }
            }
        }
    }
}
