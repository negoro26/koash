use super::{Pattern, Token};

fn cut(s: &str, from_start: bool, hit: impl Fn(usize) -> bool) -> Option<usize> {
    let mut cuts = s.char_indices().map(|(i, _)| i).chain([s.len()]);
    if from_start {
        cuts.find(|&i| hit(i))
    } else {
        cuts.rfind(|&i| hit(i))
    }
}

impl Pattern {
    pub(super) fn spec_relation(&self, s: &str) -> bool {
        let chars: Vec<char> = s.chars().collect();
        let mut next = vec![false; chars.len() + 1];
        next[chars.len()] = true;
        for token in self.tokens.iter().rev().copied() {
            let mut row = vec![false; chars.len() + 1];
            for j in (0..=chars.len()).rev() {
                row[j] = match token {
                    Token::Star => next[j] || (j < chars.len() && row[j + 1]),
                    token => j < chars.len() && self.accepts(token, chars[j]) && next[j + 1],
                };
            }
            next = row;
        }
        next[0]
    }

    pub(super) fn spec_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        cut(s, !longest, |end| self.matches(&s[..end]))
    }

    pub(super) fn spec_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        cut(s, longest, |begin| self.matches(&s[begin..]))
    }

    pub(super) fn spec_find(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let mut starts = (from..=s.len()).filter(|&i| s.is_char_boundary(i));
        starts.find_map(|start| {
            let end = self.spec_prefix(&s[start..], true)?;
            Some((start, start + end))
        })
    }
}
