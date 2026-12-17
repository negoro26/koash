use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Once;

use crossterm::cursor;
use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::queue;
use crossterm::terminal::{self, Clear, ClearType};
use shell_value::{Code, StructuredDiagnostic};

use crate::complete::complete_line;
use crate::highlight::highlight_line;
use crate::keys::{Key, KeyReader};
use shell_kernel::History;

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
    Eof,
}

pub struct LineEditor {
    pub history: History,
    keys: KeyReader,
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
        let mut buf = String::new();
        let mut cur = 0usize;
        let mut hist_idx: Option<usize> = None;
        let mut saved_draft = String::new();
        let mut search: Option<Search> = None;

        redraw(&mut stdout, prompt, &buf, cur, None, aliases)?;

        loop {
            let Some(Key { code, modifiers }) = self.keys.read()? else {
                return Ok(ReadLineResult::Eof);
            };

            if let Some(mut s) = search.take() {
                let key = s.key(&self.history, code, modifiers);
                match key {
                    SearchKey::Stay => {
                        s.draw(&mut stdout, &self.history, aliases)?;
                        search = Some(s);
                        continue;
                    }
                    SearchKey::Run => {
                        let line = s.shown(&self.history).0.to_string();
                        redraw(&mut stdout, prompt, &line, line.len(), None, aliases)?;
                        let _ = write!(stdout, "\r\n");
                        let _ = stdout.flush();
                        return Ok(ReadLineResult::Line(line));
                    }
                    SearchKey::Cancel | SearchKey::Abort => {
                        buf = s.origin;
                        cur = s.origin_cur;
                        self.show(&mut stdout, prompt, &buf, cur, hist_idx, aliases)?;
                        if matches!(key, SearchKey::Cancel) {
                            continue;
                        }
                    }
                    SearchKey::Leave => {
                        match s.found.and_then(|i| self.history.get(i).map(|e| (i, e))) {
                            Some((i, e)) => {
                                if hist_idx.is_none() {
                                    saved_draft = s.origin;
                                }
                                buf = e.command.clone();
                                cur = s.at;
                                hist_idx = Some(i);
                            }
                            None => (buf, cur) = (s.origin, s.origin_cur),
                        }
                        self.show(&mut stdout, prompt, &buf, cur, hist_idx, aliases)?;
                        if code == KeyCode::Char('j') && modifiers.contains(KeyModifiers::CONTROL) {
                            continue;
                        }
                    }
                }
            }

            let mut dirty = false;
            match (code, modifiers) {
                (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => {
                    buf.clear();
                    cur = 0;
                    hist_idx = None;
                    let _ = write!(stdout, "^C\r\n");
                    dirty = true;
                }
                (KeyCode::Char('d'), m) if m.contains(KeyModifiers::CONTROL) && buf.is_empty() => {
                    let _ = write!(stdout, "\r\n");
                    let _ = stdout.flush();
                    return Ok(ReadLineResult::Eof);
                }
                (KeyCode::Enter, _) | (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                    redraw(&mut stdout, prompt, &buf, cur, None, aliases)?;
                    let _ = write!(stdout, "\r\n");
                    let _ = stdout.flush();
                    return Ok(ReadLineResult::Line(buf));
                }
                (KeyCode::Backspace, _) if cur > 0 => {
                    cur = prev_char_boundary(&buf, cur);
                    buf.remove(cur);
                    dirty = true;
                }
                (KeyCode::Delete, _) if cur < buf.len() => {
                    buf.remove(cur);
                    dirty = true;
                }
                (KeyCode::Left, _) if cur > 0 => {
                    cur = prev_char_boundary(&buf, cur);
                    dirty = true;
                }
                (KeyCode::Right, _) if cur < buf.len() => {
                    cur = next_char_boundary(&buf, cur);
                    dirty = true;
                }
                (KeyCode::Right | KeyCode::End, _) => {
                    self.accept(&mut buf, &mut cur, hist_idx, false);
                    dirty = true;
                }
                (KeyCode::Home, _) => {
                    cur = 0;
                    dirty = true;
                }
                (KeyCode::Up, _) if !self.history.is_empty() => {
                    let next = match hist_idx {
                        None => {
                            saved_draft = buf.clone();
                            self.history.len() - 1
                        }
                        Some(i) => i.saturating_sub(1),
                    };
                    hist_idx = Some(next);
                    if let Some(entry) = self.history.get(next) {
                        buf = entry.command.clone();
                        cur = buf.len();
                        dirty = true;
                    }
                }
                (KeyCode::Down, _) => {
                    if let Some(i) = hist_idx {
                        if i + 1 < self.history.len() {
                            hist_idx = Some(i + 1);
                            if let Some(entry) = self.history.get(i + 1) {
                                buf = entry.command.clone();
                                cur = buf.len();
                            }
                        } else {
                            hist_idx = None;
                            buf = saved_draft.clone();
                            cur = buf.len();
                        }
                        dirty = true;
                    }
                }
                (KeyCode::Tab, _) => {
                    let candidates = complete_line(&buf, cur, cwd, aliases);
                    if candidates.len() == 1 {
                        apply_completion(&mut buf, &mut cur, &candidates[0], false);
                        dirty = true;
                    } else if !candidates.is_empty() {
                        let lcp = longest_common_prefix(&candidates);
                        let token_start = current_token_start(&buf, cur);
                        if lcp.len() > buf[token_start..cur].len() {
                            apply_completion(&mut buf, &mut cur, &lcp, true);
                        } else {
                            let _ = write!(stdout, "\r\n{}\r\n", candidates.join("  "));
                        }
                        dirty = true;
                    }
                }
                (KeyCode::Char('r'), m) if m.contains(KeyModifiers::CONTROL) => {
                    let s = Search::new(&buf, cur);
                    s.draw(&mut stdout, &self.history, aliases)?;
                    search = Some(s);
                }
                (KeyCode::Char('u'), m) if m.contains(KeyModifiers::CONTROL) => {
                    buf.drain(..cur);
                    cur = 0;
                    dirty = true;
                }
                (KeyCode::Char('k'), m) if m.contains(KeyModifiers::CONTROL) => {
                    buf.truncate(cur);
                    dirty = true;
                }
                (KeyCode::Char('a'), m) if m.contains(KeyModifiers::CONTROL) => {
                    cur = 0;
                    dirty = true;
                }
                (KeyCode::Char('e'), m) if m.contains(KeyModifiers::CONTROL) => {
                    self.accept(&mut buf, &mut cur, hist_idx, false);
                    dirty = true;
                }
                (KeyCode::Char('w'), m) if m.contains(KeyModifiers::CONTROL) => {
                    let start = word_back(&buf, cur, char::is_whitespace);
                    buf.drain(start..cur);
                    cur = start;
                    dirty = true;
                }
                (KeyCode::Char('b'), m) if m.contains(KeyModifiers::ALT) => {
                    cur = word_back(&buf, cur, not_alnum);
                    dirty = true;
                }
                (KeyCode::Char('f'), m) if m.contains(KeyModifiers::ALT) => {
                    if cur < buf.len() {
                        cur = word_forward(&buf, cur, not_alnum);
                    } else {
                        self.accept(&mut buf, &mut cur, hist_idx, true);
                    }
                    dirty = true;
                }
                (KeyCode::Char(c), m) if !m.contains(KeyModifiers::CONTROL) => {
                    buf.insert(cur, c);
                    cur += c.len_utf8();
                    dirty = true;
                }
                _ => {}
            }
            if dirty {
                self.show(&mut stdout, prompt, &buf, cur, hist_idx, aliases)?;
            }
        }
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

    fn show(
        &self,
        stdout: &mut io::Stdout,
        prompt: &str,
        buf: &str,
        cur: usize,
        hist_idx: Option<usize>,
        aliases: &BTreeMap<String, String>,
    ) -> Result<(), StructuredDiagnostic> {
        let ghost = self.suggestion(buf, cur, hist_idx);
        redraw(stdout, prompt, buf, cur, ghost, aliases)
    }
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

fn term_write(e: std::io::Error) -> StructuredDiagnostic {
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
