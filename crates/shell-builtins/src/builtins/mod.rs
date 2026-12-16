pub(crate) mod common;
mod fs_ops;
mod slice;
mod source;

mod alias;
mod bg;
mod cat;
mod cd;
mod command;
mod count;
mod cp;
mod declare;
mod dirstack;
mod discover;
mod echo;
mod env;
mod eval;
mod exit;
mod export;
mod fg;
mod find;
mod first;
mod flow;
mod from;
mod getopts;
mod grep;
mod group_by;
mod head;
mod help;
mod history;
mod jobs;
mod js;
mod kill;
mod last;
mod let_;
mod local;
mod ls;
mod mapfile;
mod mkdir;
mod mv;
mod patch;
mod printf;
mod ps;
mod pwd;
mod py;
mod read;
mod readonly;
mod redo;
mod refs;
mod reject;
mod rename;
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
mod sql;
mod stat;
mod stats;
mod tail;
mod tee;
mod test;
mod to;
mod trap;
mod truth;
mod tx_log;
mod type_;
mod unalias;
mod undo;
mod uniq;
mod unset;
mod wait;
mod where_;
mod which;

use crate::builtin::{Builtin, Placement, Signature};

pub static REGISTRY: &[&dyn Builtin] = &[
    &cd::Cd,
    &dirstack::Pushd,
    &dirstack::Popd,
    &dirstack::Dirs,
    &pwd::Pwd,
    &export::Export,
    &declare::Declare,
    &local::Local,
    &readonly::Readonly,
    &env::Env,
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
    &which::Which,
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
    &discover::Discover,
    &undo::Undo,
    &redo::Redo,
    &rollback::Rollback,
    &tx_log::TxLog,
    &refs::Refs,
    &rename::Rename,
    &py::Py,
    &js::Js,
    &sql::Sql,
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
];

pub fn lookup(name: &str) -> Option<&'static dyn Builtin> {
    REGISTRY.iter().copied().find(|b| {
        let sig = b.signature();
        sig.name == name || sig.aliases.contains(&name)
    })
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
