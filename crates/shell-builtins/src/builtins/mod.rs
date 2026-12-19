pub(crate) mod common;
mod dry_read;
mod fs_ops;
mod slice;
mod source;

mod alias;
mod bg;
mod builtin;
pub(crate) mod cat;
mod cd;
mod command;
mod count;
mod cp;
mod declare;
mod dirstack;
mod echo;
mod env;
mod eval;
mod exit;
mod fg;
mod find;
mod first;
mod flow;
mod from;
mod getopts;
mod grep;
mod group_by;
mod hash;
mod head;
mod help;
mod history;
mod jobs;
mod kill;
mod last;
mod let_;
mod line_matcher;
pub(crate) mod ls;
mod mapfile;
mod mkdir;
mod mv;
mod patch;
mod printf;
mod ps;
mod pwd;
mod read;
mod redo;
mod reject;
mod reverse;
mod rm;
mod rollback;
mod schema;
mod select;
mod set;
mod shift;
mod shopt;
mod skip;
mod sort_by;
mod stat;
mod stats;
mod tail;
mod tee;
mod test;
mod times;
mod to;
mod trap;
mod truth;
mod tx_log;
mod type_;
mod ulimit;
mod umask;
mod unalias;
mod undo;
mod uniq;
mod unset;
mod wait;
mod where_;

use std::sync::LazyLock;

use rustc_hash::FxHashMap;

use shell_core::Session;
use shell_core::exec::{Builtin, Placement, Registry, Signature, Stage};

pub struct Builtins;

pub static BUILTINS: Builtins = Builtins;

impl Registry for Builtins {
    fn lookup(&self, name: &str) -> Option<&'static dyn Builtin> {
        lookup(name)
    }

    fn all(&self) -> &'static [&'static dyn Builtin] {
        REGISTRY
    }

    fn fuse(&self, stages: &mut [Stage<'_>]) {
        crate::fuse::apply(stages);
    }

    fn dry_run_read_refusal(
        &self,
        session: &Session,
        name: &str,
        args: &[String],
    ) -> Option<String> {
        dry_run_read_refusal(session, name, args)
    }

    fn would_defer(&self, name: &str, args: &[String]) -> bool {
        would_defer(name, args)
    }

    fn runs_system_program_on_text(&self, name: &str, args: &[String]) -> bool {
        runs_system_program_on_text(name, args)
    }
}

pub static REGISTRY: &[&dyn Builtin] = &[
    &cd::Cd,
    &dirstack::Pushd,
    &dirstack::Popd,
    &dirstack::Dirs,
    &pwd::Pwd,
    &declare::EXPORT,
    &declare::DECLARE,
    &declare::LOCAL,
    &declare::READONLY,
    &env::Env,
    &hash::Hash,
    &ls::Ls,
    &stat::Stat,
    &cat::Cat,
    &echo::Echo,
    &head::Head,
    &tail::Tail,
    &find::Find,
    &grep::Grep,
    &patch::Patch,
    &ps::Ps,
    &kill::Kill,
    &type_::TypeCmd,
    &mkdir::Mkdir,
    &rm::Rm,
    &cp::Cp,
    &mv::Mv,
    &where_::Where,
    &select::Select,
    &reject::Reject,
    &sort_by::SortBy,
    &reverse::Reverse,
    &first::First,
    &last::Last,
    &skip::Skip,
    &count::Count,
    &uniq::Uniq,
    &group_by::GroupBy,
    &schema::SchemaCmd,
    &stats::Stats,
    &tee::Tee,
    &from::FromFormat,
    &to::ToFormat,
    &set::Set,
    &undo::Undo,
    &redo::Redo,
    &rollback::Rollback,
    &tx_log::TxLog,
    &help::Help,
    &unset::Unset,
    &exit::Exit,
    &shopt::Shopt,
    &flow::Return,
    &flow::Break,
    &flow::Continue,
    &eval::Eval,
    &source::Source,
    &trap::Trap,
    &command::Command,
    &builtin::BuiltinCmd,
    &jobs::Jobs,
    &fg::Fg,
    &bg::Bg,
    &wait::Wait,
    &alias::Alias,
    &unalias::Unalias,
    &history::HistoryList,
    &truth::TRUE,
    &truth::FALSE,
    &truth::COLON,
    &test::TEST,
    &test::BRACKET,
    &printf::Printf,
    &let_::Let,
    &getopts::Getopts,
    &mapfile::Mapfile,
    &read::Read,
    &shift::Shift,
    &times::Times,
    &umask::Umask,
    &ulimit::Ulimit,
];

static INDEX: LazyLock<FxHashMap<&'static str, &'static dyn Builtin>> = LazyLock::new(|| {
    let mut index = FxHashMap::with_capacity_and_hasher(REGISTRY.len() * 2, Default::default());
    for &builtin in REGISTRY {
        let sig = builtin.signature();
        for key in std::iter::once(sig.name).chain(sig.aliases.iter().copied()) {
            index.insert(key, builtin);
        }
    }
    index
});

pub use dry_read::dry_run_read_refusal;

pub fn lookup(name: &str) -> Option<&'static dyn Builtin> {
    INDEX.get(name).copied()
}

pub fn would_defer(name: &str, args: &[String]) -> bool {
    lookup(name).is_some_and(|builtin| {
        builtin.signature().strict_options && builtin.unsupported_option(args).is_some()
    })
}

pub fn runs_system_program_on_text(name: &str, args: &[String]) -> bool {
    lookup(name).is_some_and(|builtin| builtin.text_writes(args).is_some())
}

pub fn catalog() -> impl Iterator<Item = &'static Signature> {
    REGISTRY
        .iter()
        .map(|b| b.signature())
        .filter(|s| s.placement == Placement::Any)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_name_and_alias_is_unique() {
        let mut seen = HashSet::new();
        for builtin in REGISTRY {
            let sig = builtin.signature();
            for name in std::iter::once(sig.name).chain(sig.aliases.iter().copied()) {
                assert!(seen.insert(name), "duplicate registry name `{name}`");
            }
        }
    }
}
