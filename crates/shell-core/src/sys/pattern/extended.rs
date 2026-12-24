use std::collections::hash_map::Entry;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::{Pattern, Token, parse_class};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Optional,
    Any,
    Some,
    One,
    Not,
}

impl Group {
    fn of(c: char) -> Option<Group> {
        Some(match c {
            '?' => Group::Optional,
            '*' => Group::Any,
            '+' => Group::Some,
            '@' => Group::One,
            '!' => Group::Not,
            _ => return None,
        })
    }
}

pub fn opens_group(first: char, second: char) -> bool {
    second == '(' && Group::of(first).is_some()
}

#[derive(Debug, Clone, Copy)]
enum Item {
    Leaf(usize),
    Star,
    Open(Group),
    Bar,
    Close(Group),
}

#[derive(Debug, Clone)]
enum Op {
    Accept,
    Leaf(usize),
    Star,
    Goto(usize),
    Fork(Vec<usize>),
    Not { bodies: Vec<usize>, next: usize },
}

const ACCEPT: usize = 0;
const START: usize = 1;

#[derive(Debug, Clone)]
struct Program {
    ops: Vec<Op>,
}

struct Frame {
    at: usize,
    bodies: Vec<usize>,
    ends: Vec<usize>,
}

impl Program {
    fn build(items: impl Iterator<Item = Item>) -> Program {
        let mut ops = vec![Op::Accept];
        let mut frames: Vec<Frame> = Vec::new();
        for item in items {
            match item {
                Item::Leaf(token) => ops.push(Op::Leaf(token)),
                Item::Star => ops.push(Op::Star),
                Item::Open(_) => {
                    let at = ops.len();
                    ops.push(Op::Goto(ACCEPT));
                    frames.push(Frame {
                        at,
                        bodies: vec![at + 1],
                        ends: Vec::new(),
                    });
                }
                Item::Bar => {
                    if let Some(frame) = frames.last_mut() {
                        frame.ends.push(ops.len());
                        ops.push(Op::Goto(ACCEPT));
                        frame.bodies.push(ops.len());
                    }
                }
                Item::Close(group) => {
                    if let Some(frame) = frames.pop() {
                        close(&mut ops, group, frame);
                    }
                }
            }
        }
        ops.push(Op::Goto(ACCEPT));
        Program { ops }
    }
}

fn close(ops: &mut Vec<Op>, group: Group, frame: Frame) {
    let Frame {
        at,
        mut bodies,
        mut ends,
    } = frame;
    ends.push(ops.len());
    ops.push(Op::Goto(ACCEPT));
    let exit = ops.len();
    let resume = match group {
        Group::Not => {
            ops[at] = Op::Not { bodies, next: exit };
            return;
        }
        Group::Any => at,
        Group::Some => {
            let mut again = bodies.clone();
            again.push(exit + 1);
            ops.push(Op::Fork(again));
            exit
        }
        Group::Optional | Group::One => exit,
    };
    if matches!(group, Group::Any | Group::Optional) {
        bodies.push(exit);
    }
    ops[at] = Op::Fork(bodies);
    for end in ends {
        ops[end] = Op::Goto(resume);
    }
}

fn closers(chars: &[char]) -> Vec<Option<usize>> {
    let mut closers = vec![None; chars.len()];
    let mut open: Vec<(usize, bool)> = Vec::new();
    let mut groups = 0usize;
    let mut operator = None;
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' => i += 1,
            '[' => match parse_class(chars, i) {
                Some((_, next)) => {
                    i = next;
                    continue;
                }
                None if groups > 0 => break,
                None => {}
            },
            '(' => {
                let group = operator.is_some_and(|at| at + 1 == i);
                groups += usize::from(group);
                open.push((i, group));
            }
            ')' => {
                if let Some((at, group)) = open.pop() {
                    groups -= usize::from(group);
                    closers[at] = Some(i);
                }
            }
            c if Group::of(c).is_some() => operator = Some(i),
            _ => {}
        }
        i += 1;
    }
    closers
}

#[derive(Debug, Clone)]
pub struct Extended {
    leaves: Pattern,
    items: Vec<Item>,
    forward: Program,
}

impl Extended {
    fn compile(chars: &[char], fold: bool) -> Extended {
        let closers = closers(chars);
        let mut items = Vec::with_capacity(chars.len());
        let mut tokens = Vec::with_capacity(chars.len());
        let mut classes = Vec::new();
        let mut open: Vec<Option<Group>> = Vec::new();
        let mut leaf = |items: &mut Vec<Item>, token| {
            items.push(Item::Leaf(tokens.len()));
            tokens.push(token);
        };
        let mut i = 0;
        while let Some(&c) = chars.get(i) {
            if let Some(group) = Group::of(c)
                && chars.get(i + 1) == Some(&'(')
            {
                if closers[i + 1].is_none() {
                    for &c in &chars[i..] {
                        leaf(&mut items, Token::Lit(c));
                    }
                    break;
                }
                items.push(Item::Open(group));
                open.push(Some(group));
                i += 2;
                continue;
            }
            let mut next = i + 1;
            match (c, open.last()) {
                ('*', _) => items.push(Item::Star),
                ('?', _) => leaf(&mut items, Token::Any),
                ('[', _) => match parse_class(chars, i) {
                    Some((class, end)) => {
                        next = end;
                        classes.push(class);
                        leaf(&mut items, Token::Class(classes.len() - 1));
                    }
                    None => leaf(&mut items, Token::Lit(c)),
                },
                ('\\', _) if next < chars.len() => {
                    leaf(&mut items, Token::Lit(chars[next]));
                    next += 1;
                }
                ('|', Some(Some(_))) => items.push(Item::Bar),
                (')', Some(&group)) => {
                    open.pop();
                    match group {
                        Some(group) => items.push(Item::Close(group)),
                        None => leaf(&mut items, Token::Lit(c)),
                    }
                }
                _ => {
                    if c == '(' && closers[i].is_some() {
                        open.push(None);
                    }
                    leaf(&mut items, Token::Lit(c));
                }
            }
            i = next;
        }
        let forward = Program::build(items.iter().copied());
        Extended {
            leaves: Pattern {
                tokens,
                classes,
                fold,
            },
            items,
            forward,
        }
    }

    fn backward(&self) -> Program {
        Program::build(self.items.iter().rev().map(|&item| match item {
            Item::Open(group) => Item::Close(group),
            Item::Close(group) => Item::Open(group),
            item => item,
        }))
    }

    fn matches(&self, s: &str, hidden: bool) -> bool {
        let mut run = Run::new(&self.leaves, &self.forward);
        let hidden = hidden && s.starts_with('.');
        let mut cur = run.start(hidden);
        let mut next = Vec::new();
        for (i, c) in s.char_indices() {
            run.step(&cur, c, hidden && i == 0, &mut next);
            std::mem::swap(&mut cur, &mut next);
            if cur.is_empty() {
                return false;
            }
        }
        accepts(&cur)
    }
}

type SetId = usize;

const PLAIN: SetId = SetId::MAX;

type Thread = (usize, SetId);

fn accepts(threads: &[Thread]) -> bool {
    threads.first() == Some(&(ACCEPT, PLAIN))
}

struct Run<'a> {
    leaves: &'a Pattern,
    program: &'a Program,
    sets: Vec<Rc<[Thread]>>,
    ids: FxHashMap<Rc<[Thread]>, SetId>,
    entry: Vec<SetId>,
    moved: Vec<(usize, SetId)>,
    tick: usize,
    seen: Vec<usize>,
    mark: usize,
    pending: Vec<usize>,
}

impl<'a> Run<'a> {
    fn new(leaves: &'a Pattern, program: &'a Program) -> Run<'a> {
        let states = program.ops.len();
        let mut run = Run {
            leaves,
            program,
            sets: Vec::new(),
            ids: FxHashMap::default(),
            entry: vec![PLAIN; states],
            moved: Vec::new(),
            tick: 0,
            seen: vec![0; states],
            mark: 0,
            pending: Vec::new(),
        };
        for state in (0..states).rev() {
            if let Op::Not { bodies, .. } = &program.ops[state] {
                let mut threads = Vec::new();
                run.mark += 1;
                for &body in bodies {
                    run.spread(body, &mut threads);
                }
                run.entry[state] = run.intern(threads);
            }
        }
        run
    }

    fn start(&mut self, hidden: bool) -> Vec<Thread> {
        let mut threads = Vec::new();
        self.mark += 1;
        if hidden {
            for (state, op) in self.program.ops.iter().enumerate() {
                if matches!(op, Op::Star | Op::Not { .. }) {
                    self.seen[state] = self.mark;
                }
            }
        }
        self.spread(START, &mut threads);
        settle(&mut threads);
        threads
    }

    fn intern(&mut self, mut threads: Vec<Thread>) -> SetId {
        settle(&mut threads);
        match self.ids.entry(threads.into()) {
            Entry::Occupied(known) => *known.get(),
            Entry::Vacant(new) => {
                let id = self.sets.len();
                self.sets.push(Rc::clone(new.key()));
                self.moved.push((0, id));
                *new.insert(id)
            }
        }
    }

    fn spread(&mut self, state: usize, out: &mut Vec<Thread>) {
        self.pending.push(state);
        while let Some(state) = self.pending.pop() {
            if self.seen[state] == self.mark {
                continue;
            }
            self.seen[state] = self.mark;
            match &self.program.ops[state] {
                Op::Accept | Op::Leaf(_) => out.push((state, PLAIN)),
                Op::Star => {
                    out.push((state, PLAIN));
                    self.pending.push(state + 1);
                }
                Op::Goto(next) => self.pending.push(*next),
                Op::Fork(next) => self.pending.extend(next),
                Op::Not { next, .. } => {
                    let entry = self.entry[state];
                    out.push((state, entry));
                    if !accepts(&self.sets[entry]) {
                        self.pending.push(*next);
                    }
                }
            }
        }
    }

    fn step(&mut self, from: &[Thread], c: char, hidden: bool, out: &mut Vec<Thread>) {
        self.tick += 1;
        out.clear();
        for &(_, set) in from {
            if set != PLAIN {
                self.advance(set, c);
            }
        }
        self.move_threads(from, c, hidden, out);
        settle(out);
    }

    fn advance(&mut self, set: SetId, c: char) {
        let mut todo = vec![set];
        while let Some(&set) = todo.last() {
            if self.moved[set].0 == self.tick {
                todo.pop();
                continue;
            }
            let threads = Rc::clone(&self.sets[set]);
            let ready = todo.len();
            let inner = threads.iter().map(|&(_, inner)| inner);
            todo.extend(inner.filter(|&i| i != PLAIN && self.moved[i].0 != self.tick));
            if todo.len() == ready {
                let mut next = Vec::new();
                self.move_threads(&threads, c, false, &mut next);
                let next = self.intern(next);
                self.moved[set] = (self.tick, next);
                todo.pop();
            }
        }
    }

    fn move_threads(&mut self, from: &[Thread], c: char, hidden: bool, out: &mut Vec<Thread>) {
        self.mark += 1;
        for &(state, set) in from {
            match &self.program.ops[state] {
                &Op::Leaf(token) => {
                    let token = self.leaves.tokens[token];
                    let allowed = !hidden || matches!(token, Token::Lit(_));
                    if allowed && self.leaves.accepts(token, c) {
                        self.spread(state + 1, out);
                    }
                }
                Op::Star => self.spread(state, out),
                Op::Not { next, .. } => {
                    let set = self.moved[set].1;
                    out.push((state, set));
                    if !accepts(&self.sets[set]) {
                        self.spread(*next, out);
                    }
                }
                Op::Accept | Op::Goto(_) | Op::Fork(_) => {}
            }
        }
    }

    fn reach(
        &mut self,
        chars: impl Iterator<Item = (usize, char)>,
        origin: usize,
        longest: bool,
    ) -> Option<usize> {
        let mut cur = self.start(false);
        let mut next = Vec::new();
        let mut best = accepts(&cur).then_some(origin);
        for (at, c) in chars {
            if cur.is_empty() || (best.is_some() && !longest) {
                break;
            }
            self.step(&cur, c, false, &mut next);
            std::mem::swap(&mut cur, &mut next);
            if accepts(&cur) {
                best = Some(at);
            }
        }
        best
    }

    fn reach_forward(&mut self, s: &str, from: usize, longest: bool) -> Option<usize> {
        let ends = s[from..].char_indices();
        let ends = ends.map(|(i, c)| (from + i + c.len_utf8(), c));
        self.reach(ends, from, longest)
    }

    fn starts(&mut self, s: &str) -> Vec<bool> {
        let mut starts = vec![false; s.len() + 1];
        let entry = self.start(false);
        let mut cur = entry.clone();
        let mut next = Vec::new();
        starts[s.len()] = accepts(&cur);
        for (at, c) in s.char_indices().rev() {
            self.step(&cur, c, false, &mut next);
            next.extend_from_slice(&entry);
            settle(&mut next);
            starts[at] = accepts(&next);
            std::mem::swap(&mut cur, &mut next);
        }
        starts
    }
}

fn settle(threads: &mut Vec<Thread>) {
    threads.sort_unstable();
    threads.dedup();
}

#[derive(Debug, Clone)]
pub enum Matcher {
    Plain(Pattern),
    Extended(Extended),
}

fn has_group(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memchr_iter(b'(', bytes).any(|at| at > 0 && opens_group(char::from(bytes[at - 1]), '('))
}

impl Matcher {
    pub fn compile(segments: &[(&str, bool)], extended: bool, fold: bool) -> Matcher {
        let grouped = |(text, quoted): &(&str, bool)| !quoted && has_group(text);
        if !extended || !segments.iter().any(grouped) {
            return Matcher::Plain(Pattern::compile(segments).folded(fold));
        }
        let mut chars = Vec::new();
        for (text, quoted) in segments {
            for c in text.chars() {
                if *quoted {
                    chars.push('\\');
                }
                chars.push(c);
            }
        }
        Matcher::Extended(Extended::compile(&chars, fold))
    }

    pub fn matches(&self, s: &str) -> bool {
        match self {
            Matcher::Plain(pattern) => pattern.matches(s),
            Matcher::Extended(pattern) => pattern.matches(s, false),
        }
    }

    pub fn matches_visible(&self, name: &str) -> bool {
        match self {
            Matcher::Plain(pattern) => {
                let explicit = pattern.tokens.first() == Some(&Token::Lit('.'));
                (explicit || !name.starts_with('.')) && pattern.matches(name)
            }
            Matcher::Extended(pattern) => pattern.matches(name, true),
        }
    }

    pub fn match_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        match self {
            Matcher::Plain(pattern) => pattern.match_prefix(s, longest),
            Matcher::Extended(pattern) => {
                Run::new(&pattern.leaves, &pattern.forward).reach_forward(s, 0, longest)
            }
        }
    }

    pub fn match_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        match self {
            Matcher::Plain(pattern) => pattern.match_suffix(s, longest),
            Matcher::Extended(pattern) => {
                let backward = pattern.backward();
                let chars = s.char_indices().rev();
                Run::new(&pattern.leaves, &backward).reach(chars, s.len(), longest)
            }
        }
    }

    pub fn finder<'a>(&'a self, s: &'a str) -> Finder<'a> {
        let search = match self {
            Matcher::Plain(pattern) => Search::Plain(pattern),
            Matcher::Extended(pattern) => Search::Extended {
                starts: Run::new(&pattern.leaves, &pattern.backward()).starts(s),
                run: Run::new(&pattern.leaves, &pattern.forward),
            },
        };
        Finder { s, search }
    }
}

pub struct Finder<'a> {
    s: &'a str,
    search: Search<'a>,
}

enum Search<'a> {
    Plain(&'a Pattern),
    Extended { starts: Vec<bool>, run: Run<'a> },
}

impl Finder<'_> {
    pub fn find(&mut self, from: usize) -> Option<(usize, usize)> {
        match &mut self.search {
            Search::Plain(pattern) => pattern.find(self.s, from),
            Search::Extended { starts, run } => {
                let start = from + starts.get(from..)?.iter().position(|&start| start)?;
                Some((start, run.reach_forward(self.s, start, true)?))
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/sys/extended_pattern.rs"]
mod tests;
