use crate::builtins::common::Window;
use crate::pipeline::{Kind, Stage};

const TAG: &str = "\0window:";

pub(crate) fn tag(window: Window) -> String {
    match window {
        Window::First(n) => format!("{TAG}first:{n}"),
        Window::Last(n) => format!("{TAG}last:{n}"),
        Window::From(n) => format!("{TAG}from:{n}"),
    }
}

pub(crate) fn untag(args: &[String]) -> (Option<Window>, &[String]) {
    let tagged = args.split_first().and_then(|(head, rest)| {
        let (kind, n) = head.strip_prefix(TAG)?.split_once(':')?;
        let n = n.parse().ok()?;
        let window = match kind {
            "first" => Window::First(n),
            "last" => Window::Last(n),
            "from" => Window::From(n),
            _ => return None,
        };
        Some((window, rest))
    });
    match tagged {
        Some((window, rest)) => (Some(window), rest),
        None => (None, args),
    }
}

fn count(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn is_plain_cat(stage: &Stage<'_>) -> bool {
    matches!(&stage.kind, Kind::Builtin(b) if b.signature().name == "cat")
        && stage.redirs.is_empty()
        && stage.env.is_empty()
        && stage.assigns.is_empty()
        && stage.arrays.is_empty()
        && stage.argv.len() > 1
        && stage.argv[1..].iter().all(|a| !a.starts_with('-'))
}

fn window_of(stage: &Stage<'_>) -> Option<(Window, Option<&'static [&'static str]>)> {
    let Kind::Builtin(builtin) = &stage.kind else {
        return None;
    };
    if !stage.redirs.is_empty() {
        return None;
    }
    let args: Vec<&str> = stage.argv.get(1..)?.iter().map(String::as_str).collect();
    let drop_none: &'static [&'static str] = &["0"];
    let tail_all: &'static [&'static str] = &["-n", "+1"];
    Some(match (builtin.signature().name, args.as_slice()) {
        ("first", []) => (Window::First(1), None),
        ("first", [n]) => (Window::First(count(n)?), None),
        ("last", []) => (Window::Last(1), None),
        ("last", [n]) => (Window::Last(count(n)?), None),
        ("skip", []) => (Window::From(2), Some(drop_none)),
        ("skip", [n]) => (Window::From(count(n)?.saturating_add(1)), Some(drop_none)),
        ("head", []) => (Window::First(10), None),
        ("head", ["-n", n]) => (Window::First(count(n)?), None),
        ("tail", []) => (Window::Last(10), None),
        ("tail", ["-n", n]) => match n.strip_prefix('+') {
            Some(from) => (Window::From(count(from)?.max(1)), Some(tail_all)),
            None => (Window::Last(count(n)?), None),
        },
        _ => return None,
    })
}

pub(crate) fn apply(stages: &mut [Stage<'_>]) {
    let [cat, next, ..] = stages else { return };
    if !is_plain_cat(cat) {
        return;
    }
    let Some((window, rewrite)) = window_of(next) else {
        return;
    };
    cat.argv.insert(1, tag(window));
    if let Some(args) = rewrite {
        next.argv.truncate(1);
        next.argv.extend(args.iter().map(|a| (*a).to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::lookup;

    fn stage(words: &[&str]) -> Option<Stage<'static>> {
        let argv: Vec<String> = words.iter().map(|w| (*w).to_string()).collect();
        Some(Stage::new(Kind::Builtin(lookup(words[0])?), argv))
    }

    fn fused(first: &[&str], second: &[&str]) -> Option<(Vec<String>, Vec<String>)> {
        let mut stages = [stage(first)?, stage(second)?];
        apply(&mut stages);
        let [a, b] = stages;
        Some((a.argv, b.argv))
    }

    fn unchanged(first: &[&str], second: &[&str]) -> bool {
        fused(first, second)
            .is_some_and(|(a, b)| a.iter().eq(first.iter()) && b.iter().eq(second.iter()))
    }

    #[test]
    fn windows_are_tagged_onto_cat() {
        let cases: [(&[&str], Window); 8] = [
            (&["last", "3"], Window::Last(3)),
            (&["last"], Window::Last(1)),
            (&["first", "4"], Window::First(4)),
            (&["head", "-n", "2"], Window::First(2)),
            (&["tail", "-n", "7"], Window::Last(7)),
            (&["tail"], Window::Last(10)),
            (&["skip", "5"], Window::From(6)),
            (&["tail", "-n", "+5"], Window::From(5)),
        ];
        for (verb, window) in cases {
            let (cat, _) = fused(&["cat", "a", "b"], verb).unwrap_or_default();
            assert_eq!(untag(&cat[1..]), (Some(window), &cat[2..]), "{verb:?}");
            assert_eq!(cat[2..], ["a", "b"]);
        }
    }

    #[test]
    fn skip_windows_leave_an_identity_stage_behind() {
        let (_, skip) = fused(&["cat", "a"], &["skip", "5"]).unwrap_or_default();
        assert_eq!(skip, ["skip", "0"]);
        let (_, tail) = fused(&["cat", "a"], &["tail", "-n", "+5"]).unwrap_or_default();
        assert_eq!(tail, ["tail", "-n", "+1"]);
    }

    #[test]
    fn only_row_preserving_cat_pipelines_fuse() {
        assert!(unchanged(&["cat", "-r", "a"], &["last", "3"]));
        assert!(unchanged(&["cat", "-", "a"], &["last", "3"]));
        assert!(unchanged(&["cat"], &["last", "3"]));
        assert!(unchanged(&["cat", "a"], &["last", "x"]));
        assert!(unchanged(&["cat", "a"], &["last", "3", "4"]));
        assert!(unchanged(&["cat", "a"], &["head", "-c", "4"]));
        assert!(unchanged(&["cat", "a"], &["tail", "-n", "+"]));
        assert!(unchanged(&["cat", "a"], &["count"]));
        assert!(unchanged(&["ls", "a"], &["last", "3"]));
    }
}
