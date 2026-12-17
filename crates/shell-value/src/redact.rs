use std::borrow::Cow;
use std::collections::BTreeMap;

const SECRET_SUFFIXES: [&str; 4] = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];
const MIN_SECRET_LEN: usize = 8;
const MASK: &str = "[REDACTED]";

#[derive(Debug, Default, Clone)]
pub struct Redactor {
    needles: Vec<String>,
}

fn json_escaped(secret: &str) -> String {
    let quoted = serde_json::Value::from(secret).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

fn csv_quoted(secret: &str) -> String {
    secret.replace('"', "\"\"")
}

fn markdown_escaped(secret: &str) -> String {
    secret
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', " ")
        .replace('\r', "")
}

fn tsv_escaped(secret: &str) -> String {
    secret
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

impl Redactor {
    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        let secrets = env.iter().filter(|(name, value)| {
            let upper = name.to_ascii_uppercase();
            value.len() >= MIN_SECRET_LEN && SECRET_SUFFIXES.iter().any(|s| upper.ends_with(s))
        });
        let forms: [fn(&str) -> String; 5] = [
            str::to_string,
            json_escaped,
            csv_quoted,
            markdown_escaped,
            tsv_escaped,
        ];
        let needles = secrets
            .flat_map(|(_, value)| forms.iter().map(|form| form(value)))
            .filter(|needle| needle.len() >= MIN_SECRET_LEN)
            .collect();
        Self { needles }.ordered()
    }

    pub fn union(mut self, other: Self) -> Self {
        self.needles.extend(other.needles);
        self.ordered()
    }

    fn ordered(mut self) -> Self {
        self.needles
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.needles.dedup();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.needles.is_empty()
    }

    pub fn overhang(&self) -> usize {
        self.needles.first().map_or(0, |longest| longest.len() - 1)
    }

    pub fn masks(&self, text: &str) -> bool {
        self.needles
            .iter()
            .any(|needle| text.contains(needle.as_str()))
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for needle in &self.needles {
            if out.contains(needle.as_str()) {
                out = Cow::Owned(out.replace(needle.as_str(), MASK));
            }
        }
        out
    }

    pub fn bytes(&self, bytes: Vec<u8>) -> Vec<u8> {
        self.needles.iter().fold(bytes, |bytes, needle| {
            replace_bytes(&bytes, needle.as_bytes()).unwrap_or(bytes)
        })
    }

    pub fn json(&self, value: &mut serde_json::Value) {
        use serde_json::Value;
        match value {
            Value::String(text) => {
                if let Cow::Owned(clean) = self.text(text) {
                    *text = clean;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.json(item)),
            Value::Object(map) => {
                let entries = std::mem::take(map);
                for (key, mut item) in entries {
                    self.json(&mut item);
                    map.insert(self.text(&key).into_owned(), item);
                }
            }
            Value::Number(number) => {
                if self.masks(&number.to_string()) {
                    *value = Value::String(MASK.to_string());
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }

    pub fn json_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(mut value) => {
                self.json(&mut value);
                Cow::Owned(value.to_string())
            }
            Err(_) => self.text(text),
        }
    }
}

fn replace_bytes(hay: &[u8], needle: &[u8]) -> Option<Vec<u8>> {
    let mut out: Option<Vec<u8>> = None;
    let (mut copied, mut at) = (0, 0);
    while let Some(found) = hay[at..].windows(needle.len()).position(|w| w == needle) {
        let start = at + found;
        let out = out.get_or_insert_with(|| Vec::with_capacity(hay.len()));
        out.extend_from_slice(&hay[copied..start]);
        out.extend_from_slice(MASK.as_bytes());
        copied = start + needle.len();
        at = copied;
    }
    let mut out = out?;
    out.extend_from_slice(&hay[copied..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::from_env(&BTreeMap::from([
            ("API_TOKEN".into(), "s3cr3t-value".into()),
            ("SHORT_KEY".into(), "short".into()),
            ("PLAIN".into(), "not-a-secret-name".into()),
        ]))
    }

    #[test]
    fn a_secret_is_masked_in_text_bytes_and_json_but_nothing_else_is() {
        let r = redactor();
        assert_eq!(
            r.text("a s3cr3t-value b short not-a-secret-name"),
            "a [REDACTED] b short not-a-secret-name"
        );
        assert_eq!(
            r.bytes(b"x s3cr3t-valuey s3cr3t-value".to_vec()),
            b"x [REDACTED]y [REDACTED]"
        );
        assert_eq!(
            r.json_text(r#"{"s3cr3t-value":["s3cr3t-value",1]}"#),
            r#"{"[REDACTED]":["[REDACTED]",1]}"#
        );
    }

    #[test]
    fn a_secret_with_json_escapes_is_masked_inside_json_text() {
        let r = Redactor::from_env(&BTreeMap::from([(
            "A_TOKEN".into(),
            "pa\"ss\\word1".into(),
        )]));
        let raw = serde_json::json!({"k": "pa\"ss\\word1"}).to_string();
        assert_eq!(r.json_text(&raw), r#"{"k":"[REDACTED]"}"#);
    }

    #[test]
    fn a_secret_is_masked_in_every_form_the_serializers_write_it() {
        let secret = "-----BEGIN-----\nab\"cd\\ef|gh\t-----END-----";
        let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
        let json = serde_json::to_string(secret)
            .unwrap()
            .trim_matches('"')
            .to_string();
        for written in [
            secret.to_string(),
            json,
            secret.replace('"', "\"\""),
            secret
                .replace('\\', "\\\\")
                .replace('|', "\\|")
                .replace('\n', " "),
            secret
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\t', "\\t"),
        ] {
            let line = format!("x={written};");
            assert_eq!(r.text(&line), "x=[REDACTED];", "{line}");
        }
    }

    #[test]
    fn a_number_that_prints_as_a_secret_is_masked_in_json_and_others_stay() {
        let r = Redactor::from_env(&BTreeMap::from([("DB_PASSWORD".into(), "48151623".into())]));
        let mut value = serde_json::json!([48151623, 4815162, "48151623"]);
        r.json(&mut value);
        assert_eq!(
            value,
            serde_json::json!(["[REDACTED]", 4815162, "[REDACTED]"])
        );
    }

    #[test]
    fn a_form_that_shrinks_below_the_minimum_is_not_a_needle() {
        let carriage_returns =
            Redactor::from_env(&BTreeMap::from([("X_TOKEN".into(), "\r".repeat(8))]));
        assert_eq!(carriage_returns.bytes(b"plain".to_vec()), b"plain");
        assert_eq!(carriage_returns.text("plain"), "plain");
        let padded = Redactor::from_env(&BTreeMap::from([(
            "X_TOKEN".into(),
            "ab\r\r\r\r\r\r".into(),
        )]));
        assert_eq!(padded.text("ab cab"), "ab cab");
    }

    #[test]
    fn redactors_unite_and_keep_the_longest_needle_first() {
        let a = Redactor::from_env(&BTreeMap::from([("A_TOKEN".into(), "abcdefgh".into())]));
        let b = Redactor::from_env(&BTreeMap::from([("B_TOKEN".into(), "abcdefghij".into())]));
        let both = a.union(b);
        assert_eq!(both.text("abcdefghij abcdefgh"), "[REDACTED] [REDACTED]");
        assert_eq!(both.overhang(), 9);
    }
}
