use std::borrow::Cow;
use std::collections::BTreeMap;

const SECRET_SUFFIXES: [&str; 4] = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];
const MIN_SECRET_LEN: usize = 8;
const MASK: &str = "[REDACTED]";

#[derive(Debug, Default, Clone)]
pub struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        let mut secrets: Vec<String> = env
            .iter()
            .filter(|(name, value)| {
                let upper = name.to_ascii_uppercase();
                value.len() >= MIN_SECRET_LEN
                    && SECRET_SUFFIXES.iter().any(|suffix| upper.ends_with(suffix))
            })
            .map(|(_, value)| value.clone())
            .collect();
        secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        secrets.dedup();
        Self { secrets }
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for secret in &self.secrets {
            if out.contains(secret.as_str()) {
                out = Cow::Owned(out.replace(secret.as_str(), MASK));
            }
        }
        out
    }

    pub fn bytes(&self, bytes: Vec<u8>) -> Vec<u8> {
        self.secrets.iter().fold(bytes, |bytes, secret| {
            replace_bytes(&bytes, secret.as_bytes()).unwrap_or(bytes)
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
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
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
}
