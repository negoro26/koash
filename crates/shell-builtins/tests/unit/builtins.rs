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
