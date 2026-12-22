use super::*;

fn strings(alphabet: &[char], max: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut layer = vec![String::new()];
    for _ in 0..max {
        layer = layer
            .iter()
            .flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}")))
            .collect();
        all.extend(layer.iter().cloned());
    }
    all
}

#[test]
fn split_value_matches_split_fields() {
    for ifs in [" \t\n", ":", ": ", " :\n", ""] {
        for value in strings(&['a', ' ', ':', '\n'], 6) {
            let syms: Vec<Sym> = value
                .chars()
                .map(|ch| Sym {
                    ch,
                    kind: Kind::Value,
                })
                .collect();
            let expected: Vec<String> = split_fields(&syms, ifs)
                .into_iter()
                .filter(|f| !f.syms.is_empty() || f.keep)
                .map(|f| f.syms.iter().map(|s| s.ch).collect())
                .collect();
            let mut got = Vec::new();
            split_value(&value, ifs, &mut got);
            assert_eq!(got, expected, "ifs {ifs:?} value {value:?}");
        }
    }
}
