use grep_matcher::{ByteSet, Match, Matcher, NoCaptures, NoError};
use regex_automata::Input;
use regex_automata::meta::{BuildError, Regex};
use regex_syntax::ParserBuilder;
use regex_syntax::hir::{Class, Hir, HirKind, Look};

const NFA_SIZE_LIMIT: usize = 100 << 20;
const ONEPASS_SIZE_LIMIT: usize = 10 << 20;
const HYBRID_CACHE_CAPACITY: usize = 1000 << 20;

#[derive(Debug)]
pub(crate) struct LineMatcher {
    regex: Regex,
    newline_free: Option<ByteSet>,
}

pub(crate) struct LineMatcherBuilder {
    pub(crate) ignore_case: bool,
    pub(crate) fixed: bool,
    pub(crate) word: bool,
}

impl LineMatcherBuilder {
    pub(crate) fn build(&self, pattern: &str) -> Result<LineMatcher, String> {
        let body = if self.fixed {
            regex_syntax::escape(pattern)
        } else {
            pattern.to_string()
        };
        let mut hir = ParserBuilder::new()
            .utf8(false)
            .case_insensitive(self.ignore_case)
            .build()
            .parse(&format!("(?:{body})"))
            .map_err(|e| e.to_string())?;
        if self.word {
            hir = Hir::concat(vec![
                Hir::look(Look::WordStartHalfUnicode),
                hir,
                Hir::look(Look::WordEndHalfUnicode),
            ]);
        }
        let config = Regex::config()
            .utf8_empty(false)
            .nfa_size_limit(Some(NFA_SIZE_LIMIT))
            .onepass_size_limit(Some(ONEPASS_SIZE_LIMIT))
            .hybrid_cache_capacity(HYBRID_CACHE_CAPACITY);
        let regex = Regex::builder()
            .configure(config)
            .build_from_hir(&hir)
            .map_err(build_message)?;
        let newline_free = (!may_match_newline(&hir)).then(|| {
            let mut set = ByteSet::empty();
            set.add(b'\n');
            set
        });
        Ok(LineMatcher {
            regex,
            newline_free,
        })
    }
}

fn build_message(error: BuildError) -> String {
    match error.size_limit() {
        Some(limit) => format!("compiled regex exceeds size limit of {limit}"),
        None => error.to_string(),
    }
}

fn may_match_newline(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Empty => false,
        HirKind::Literal(literal) => literal.0.contains(&b'\n'),
        HirKind::Class(Class::Unicode(class)) => {
            class.iter().any(|r| r.start() <= '\n' && '\n' <= r.end())
        }
        HirKind::Class(Class::Bytes(class)) => {
            class.iter().any(|r| r.start() <= b'\n' && b'\n' <= r.end())
        }
        HirKind::Look(look) => matches!(
            look,
            Look::Start | Look::End | Look::StartLF | Look::EndLF | Look::StartCRLF | Look::EndCRLF
        ),
        HirKind::Repetition(rep) => may_match_newline(&rep.sub),
        HirKind::Capture(capture) => may_match_newline(&capture.sub),
        HirKind::Concat(parts) | HirKind::Alternation(parts) => parts.iter().any(may_match_newline),
    }
}

impl Matcher for LineMatcher {
    type Captures = NoCaptures;
    type Error = NoError;

    fn find_at(&self, haystack: &[u8], at: usize) -> Result<Option<Match>, NoError> {
        let input = Input::new(haystack).span(at..haystack.len());
        Ok(self
            .regex
            .find(input)
            .map(|m| Match::new(m.start(), m.end())))
    }

    fn new_captures(&self) -> Result<NoCaptures, NoError> {
        Ok(NoCaptures::new())
    }

    fn shortest_match_at(&self, haystack: &[u8], at: usize) -> Result<Option<usize>, NoError> {
        let input = Input::new(haystack).span(at..haystack.len());
        Ok(self.regex.search_half(&input).map(|half| half.offset()))
    }

    fn non_matching_bytes(&self) -> Option<&ByteSet> {
        self.newline_free.as_ref()
    }
}
