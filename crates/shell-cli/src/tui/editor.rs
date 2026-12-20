use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Once;

use crossterm::cursor;
use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::queue;
use crossterm::terminal::{self, Clear, ClearType};
use shell_core::History;
use shell_core::value::{Code, StructuredDiagnostic};

use super::complete::complete_line;
use super::highlight::highlight_line;
use super::keys::{Key, KeyReader};

static PANIC_HOOK_INIT: Once = Once::new();

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> Result<Self, StructuredDiagnostic> {
        PANIC_HOOK_INIT.call_once(|| {
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let _ = terminal::disable_raw_mode();
                prev(info);
            }));
        });
        terminal::enable_raw_mode()
            .map_err(|e| StructuredDiagnostic::from_io(Code::RawMode, &e, None))?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

pub enum ReadLineResult {
    Line(String),
    Interrupted,
    Eof,
}

pub struct LineEditor {
    pub history: History,
    keys: KeyReader,
}

enum KeyFlow {
    Continue,
    Redraw,
    Done(ReadLineResult),
}

#[derive(Default)]
struct EditState {
    buf: String,
    cur: usize,
    hist_idx: Option<usize>,
    saved_draft: String,
    search: Option<Search>,
}

impl LineEditor {
    pub fn new() -> Self {
        Self {
            history: History::load_default(),
            keys: KeyReader::default(),
        }
    }

    pub fn read_line(
        &mut self,
        prompt: &str,
        cwd: &Path,
        aliases: &BTreeMap<String, String>,
    ) -> Result<ReadLineResult, StructuredDiagnostic> {
        let _guard = RawModeGuard::enter()?;
        let mut stdout = io::stdout();
        let mut state = EditState::default();
        redraw(&mut stdout, prompt, &state.buf, state.cur, None, aliases)?;

        loop {
            let Some(key) = self.keys.read()? else {
                return Ok(ReadLineResult::Eof);
            };
            if let Some(s) = state.search.take() {
                match self.handle_search(&mut stdout, prompt, aliases, &mut state, s, &key)? {
                    KeyFlow::Continue => continue,
                    KeyFlow::Done(res) => return Ok(res),
                    KeyFlow::Redraw => {}
                }
            }
            match self.handle_key(&mut stdout, prompt, cwd, aliases, &mut state, &key)? {
                KeyFlow::Continue => {}
                KeyFlow::Redraw => self.show_state(&mut stdout, prompt, &state, aliases)?,
                KeyFlow::Done(res) => return Ok(res),
            }
        }
    }

    fn handle_search(
        &self,
        stdout: &mut io::Stdout,
        prompt: &str,
        aliases: &BTreeMap<String, String>,
        state: &mut EditState,
        mut s: Search,
        &Key { code, modifiers }: &Key,
    ) -> Result<KeyFlow, StructuredDiagnostic> {
        let key = s.key(&self.history, code, modifiers);
        match key {
            SearchKey::Stay => {
                s.draw(stdout, &self.history, aliases)?;
                state.search = Some(s);
                Ok(KeyFlow::Continue)
            }
            SearchKey::Run => {
                let line = s.shown(&self.history).0.to_string();
                finish_line(stdout, prompt, &line, line.len(), aliases)
            }
            SearchKey::Cancel | SearchKey::Abort => {
                state.buf = s.origin;
                state.cur = s.origin_cur;
                self.show_state(stdout, prompt, state, aliases)?;
                Ok(if matches!(key, SearchKey::Cancel) {
                    KeyFlow::Continue
                } else {
                    KeyFlow::Redraw
                })
            }
            SearchKey::Leave => {
                match s.found.and_then(|i| self.history.get(i).map(|e| (i, e))) {
                    Some((i, e)) => {
                        if state.hist_idx.is_none() {
                            state.saved_draft = s.origin;
                        }
                        state.buf = e.command.clone();
                        state.cur = s.at;
                        state.hist_idx = Some(i);
                    }
                    None => (state.buf, state.cur) = (s.origin, s.origin_cur),
                }
                self.show_state(stdout, prompt, state, aliases)?;
                Ok(
                    if code == KeyCode::Char('j') && modifiers.contains(KeyModifiers::CONTROL) {
                        KeyFlow::Continue
                    } else {
                        KeyFlow::Redraw
                    },
                )
            }
        }
    }

    fn handle_key(
        &self,
        stdout: &mut io::Stdout,
        prompt: &str,
        cwd: &Path,
        aliases: &BTreeMap<String, String>,
        state: &mut EditState,
        &Key { code, modifiers }: &Key,
    ) -> Result<KeyFlow, StructuredDiagnostic> {
        let ctrl = modifiers.contains(KeyModifiers::CONTROL);
        let alt = modifiers.contains(KeyModifiers::ALT);
        match (code, modifiers) {
            (KeyCode::Char('c'), _) if ctrl => {
                let _ = write!(stdout, "^C\r\n");
                let _ = stdout.flush();
                return Ok(KeyFlow::Done(ReadLineResult::Interrupted));
            }
            (KeyCode::Char('d'), _) if ctrl && state.buf.is_empty() => {
                let _ = write!(stdout, "\r\n");
                let _ = stdout.flush();
                return Ok(KeyFlow::Done(ReadLineResult::Eof));
            }
            (KeyCode::Enter, _) | (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                let line = std::mem::take(&mut state.buf);
                return finish_line(stdout, prompt, &line, state.cur, aliases);
            }
            (KeyCode::Backspace, _) if state.cur > 0 => {
                state.cur = prev_char_boundary(&state.buf, state.cur);
                state.buf.remove(state.cur);
            }
            (KeyCode::Delete, _) if state.cur < state.buf.len() => {
                state.buf.remove(state.cur);
            }
            (KeyCode::Left, _) if state.cur > 0 => {
                state.cur = prev_char_boundary(&state.buf, state.cur);
            }
            (KeyCode::Right, _) if state.cur < state.buf.len() => {
                state.cur = next_char_boundary(&state.buf, state.cur);
            }
            (KeyCode::Right | KeyCode::End, _) => {
                self.accept(&mut state.buf, &mut state.cur, state.hist_idx, false);
            }
            (KeyCode::Home, _) => state.cur = 0,
            (KeyCode::Up, _) if !self.history.is_empty() => self.history_prev(state),
            (KeyCode::Down, _) => {
                if !self.history_next(state) {
                    return Ok(KeyFlow::Continue);
                }
            }
            (KeyCode::Tab, _) => {
                if !tab_complete(stdout, &mut state.buf, &mut state.cur, cwd, aliases) {
                    return Ok(KeyFlow::Continue);
                }
            }
            (KeyCode::Char('r'), _) if ctrl => {
                let s = Search::new(&state.buf, state.cur);
                s.draw(stdout, &self.history, aliases)?;
                state.search = Some(s);
                return Ok(KeyFlow::Continue);
            }
            (KeyCode::Char('u'), _) if ctrl => {
                state.buf.drain(..state.cur);
                state.cur = 0;
            }
            (KeyCode::Char('k'), _) if ctrl => state.buf.truncate(state.cur),
            (KeyCode::Char('a'), _) if ctrl => state.cur = 0,
            (KeyCode::Char('e'), _) if ctrl => {
                self.accept(&mut state.buf, &mut state.cur, state.hist_idx, false);
            }
            (KeyCode::Char('w'), _) if ctrl => {
                let start = word_back(&state.buf, state.cur, char::is_whitespace);
                state.buf.drain(start..state.cur);
                state.cur = start;
            }
            (KeyCode::Char('b'), _) if alt => {
                state.cur = word_back(&state.buf, state.cur, not_alnum);
            }
            (KeyCode::Char('f'), _) if alt => {
                if state.cur < state.buf.len() {
                    state.cur = word_forward(&state.buf, state.cur, not_alnum);
                } else {
                    self.accept(&mut state.buf, &mut state.cur, state.hist_idx, true);
                }
            }
            (KeyCode::Char(c), _) if !ctrl => {
                state.buf.insert(state.cur, c);
                state.cur += c.len_utf8();
            }
            _ => return Ok(KeyFlow::Continue),
        }
        Ok(KeyFlow::Redraw)
    }

    fn history_prev(&self, state: &mut EditState) {
        let next = match state.hist_idx {
            None => {
                state.saved_draft = state.buf.clone();
                self.history.len() - 1
            }
            Some(i) => i.saturating_sub(1),
        };
        state.hist_idx = Some(next);
        if let Some(entry) = self.history.get(next) {
            state.buf = entry.command.clone();
            state.cur = state.buf.len();
        }
    }

    fn history_next(&self, state: &mut EditState) -> bool {
        let Some(i) = state.hist_idx else {
            return false;
        };
        if i + 1 < self.history.len() {
            state.hist_idx = Some(i + 1);
            if let Some(entry) = self.history.get(i + 1) {
                state.buf = entry.command.clone();
                state.cur = state.buf.len();
            }
        } else {
            state.hist_idx = None;
            state.buf = state.saved_draft.clone();
            state.cur = state.buf.len();
        }
        true
    }

    fn suggestion(&self, buf: &str, cur: usize, hist_idx: Option<usize>) -> Option<&str> {
        (hist_idx.is_none() && cur == buf.len())
            .then(|| self.history.suggest_prefix(buf))
            .flatten()
    }

    fn accept(&self, buf: &mut String, cur: &mut usize, hist_idx: Option<usize>, one_word: bool) {
        if let Some(rest) = self.suggestion(buf, *cur, hist_idx) {
            let end = if one_word {
                word_forward(rest, 0, not_alnum)
            } else {
                rest.len()
            };
            buf.push_str(&rest[..end]);
        }
        *cur = buf.len();
    }

    fn show_state(
        &self,
        stdout: &mut io::Stdout,
        prompt: &str,
        state: &EditState,
        aliases: &BTreeMap<String, String>,
    ) -> Result<(), StructuredDiagnostic> {
        let ghost = self.suggestion(&state.buf, state.cur, state.hist_idx);
        redraw(stdout, prompt, &state.buf, state.cur, ghost, aliases)
    }
}

fn finish_line(
    stdout: &mut io::Stdout,
    prompt: &str,
    line: &str,
    cur: usize,
    aliases: &BTreeMap<String, String>,
) -> Result<KeyFlow, StructuredDiagnostic> {
    redraw(stdout, prompt, line, cur, None, aliases)?;
    let _ = write!(stdout, "\r\n");
    let _ = stdout.flush();
    Ok(KeyFlow::Done(ReadLineResult::Line(line.to_string())))
}

fn tab_complete(
    stdout: &mut io::Stdout,
    buf: &mut String,
    cur: &mut usize,
    cwd: &Path,
    aliases: &BTreeMap<String, String>,
) -> bool {
    let candidates = complete_line(buf, *cur, cwd, aliases);
    if candidates.len() == 1 {
        apply_completion(buf, cur, &candidates[0], false);
        return true;
    }
    if candidates.is_empty() {
        return false;
    }
    let lcp = longest_common_prefix(&candidates);
    let token_start = current_token_start(buf, *cur);
    if lcp.len() > buf[token_start..*cur].len() {
        apply_completion(buf, cur, &lcp, true);
    } else {
        let _ = write!(stdout, "\r\n{}\r\n", candidates.join("  "));
    }
    true
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

fn term_write(e: io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::TermWrite, &e, None)
}

fn redraw(
    stdout: &mut io::Stdout,
    prompt: &str,
    buf: &str,
    cur: usize,
    ghost: Option<&str>,
    aliases: &BTreeMap<String, String>,
) -> Result<(), StructuredDiagnostic> {
    let highlighted = highlight_line(buf, aliases);
    let char_offset = buf.get(..cur).map(|s| s.chars().count()).unwrap_or(0);
    let target_col = (prompt.chars().count() + char_offset) as u16;

    queue!(
        stdout,
        cursor::MoveToColumn(0),
        Clear(ClearType::UntilNewLine)
    )
    .map_err(term_write)?;
    write!(stdout, "{prompt}{highlighted}").map_err(term_write)?;
    if let Some(rest) = ghost {
        write!(stdout, "\x1b[90m{rest}\x1b[0m").map_err(term_write)?;
    }
    queue!(stdout, cursor::MoveToColumn(target_col)).map_err(term_write)?;
    stdout.flush().map_err(term_write)?;
    Ok(())
}

enum SearchKey {
    Stay,
    Cancel,
    Abort,
    Run,
    Leave,
}

struct Search {
    query: String,
    found: Option<usize>,
    at: usize,
    failed: bool,
    origin: String,
    origin_cur: usize,
}

impl Search {
    fn new(origin: &str, origin_cur: usize) -> Self {
        Self {
            query: String::new(),
            found: None,
            at: 0,
            failed: false,
            origin: origin.to_string(),
            origin_cur,
        }
    }

    fn key(&mut self, history: &History, code: KeyCode, mods: KeyModifiers) -> SearchKey {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Esc => SearchKey::Cancel,
            KeyCode::Char('g') if ctrl => SearchKey::Cancel,
            KeyCode::Char('c') if ctrl => SearchKey::Abort,
            KeyCode::Enter => SearchKey::Run,
            KeyCode::Char('r') if ctrl => {
                self.step(history, self.found, true);
                SearchKey::Stay
            }
            KeyCode::Backspace => {
                if self.query.pop().is_some() {
                    if self.query.is_empty() {
                        self.failed = false;
                    } else {
                        self.found = None;
                        self.step(history, None, false);
                    }
                }
                SearchKey::Stay
            }
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                self.query.push(c);
                self.step(history, self.found, false);
                SearchKey::Stay
            }
            _ => SearchKey::Leave,
        }
    }

    fn step(&mut self, history: &History, from: Option<usize>, older: bool) {
        if self.query.is_empty() {
            return;
        }
        let (end, skip) = match from {
            Some(i) if older => (i, history.get(i).map(|e| e.command.as_str())),
            Some(i) => (i + 1, None),
            None => (history.len(), None),
        };
        match history.search_back(&self.query, end, skip) {
            Some(i) => {
                self.found = Some(i);
                self.at = history
                    .get(i)
                    .and_then(|e| e.command.find(&self.query))
                    .unwrap_or(0);
                self.failed = false;
            }
            None => self.failed = true,
        }
    }

    fn shown<'a>(&'a self, history: &'a History) -> (&'a str, usize) {
        match self.found.and_then(|i| history.get(i)) {
            Some(e) => (e.command.as_str(), self.at),
            None => (self.origin.as_str(), self.origin_cur),
        }
    }

    fn draw(
        &self,
        stdout: &mut io::Stdout,
        history: &History,
        aliases: &BTreeMap<String, String>,
    ) -> Result<(), StructuredDiagnostic> {
        let (text, at) = self.shown(history);
        let label = if self.failed {
            "failed reverse-i-search"
        } else {
            "reverse-i-search"
        };
        let prompt = format!("({label})'{}': ", self.query);
        redraw(stdout, &prompt, text, at, None, aliases)
    }
}

fn word_back(buf: &str, cur: usize, is_sep: fn(char) -> bool) -> usize {
    let mut pos = cur;
    let mut chars = buf[..cur].char_indices().rev().peekable();
    while let Some(&(i, c)) = chars.peek() {
        if !is_sep(c) {
            break;
        }
        pos = i;
        chars.next();
    }
    while let Some(&(i, c)) = chars.peek() {
        if is_sep(c) {
            break;
        }
        pos = i;
        chars.next();
    }
    pos
}

fn word_forward(buf: &str, cur: usize, is_sep: fn(char) -> bool) -> usize {
    let mut pos = cur;
    let mut chars = buf[cur..].char_indices().peekable();
    while let Some(&(i, c)) = chars.peek() {
        if !is_sep(c) {
            break;
        }
        pos = cur + i + c.len_utf8();
        chars.next();
    }
    while let Some(&(i, c)) = chars.peek() {
        if is_sep(c) {
            break;
        }
        pos = cur + i + c.len_utf8();
        chars.next();
    }
    pos
}

fn not_alnum(c: char) -> bool {
    !c.is_alphanumeric()
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    (0..idx).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    ((idx + 1)..=s.len())
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(s.len())
}

fn current_token_start(buf: &str, cur: usize) -> usize {
    let prefix = buf.get(..cur).unwrap_or(buf);
    prefix
        .rfind(|c: char| c.is_whitespace() || c == '|')
        .map(|i| i + 1)
        .unwrap_or(0)
}

fn apply_completion(buf: &mut String, cur: &mut usize, completion: &str, partial: bool) {
    let start = current_token_start(buf, *cur);
    let mut replacement = completion.to_string();
    if !partial && !replacement.ends_with('/') {
        replacement.push(' ');
    }
    buf.replace_range(start..*cur, &replacement);
    *cur = start + replacement.len();
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut len = first.len();
    for item in items.iter().skip(1) {
        len = len.min(item.len());
        for (i, (a, b)) in first.bytes().zip(item.bytes()).enumerate() {
            if a != b {
                len = len.min(i);
                break;
            }
        }
    }
    first.get(..len).unwrap_or("").to_string()
}
