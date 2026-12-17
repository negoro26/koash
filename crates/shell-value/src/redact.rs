use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;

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

fn compact_escaped(secret: &str) -> String {
    secret.replace('\n', "\\n")
}

fn json_ascii(secret: &str) -> String {
    json_escaped(secret)
        .chars()
        .fold(String::new(), |mut out, ch| {
            if ch.is_ascii() {
                out.push(ch);
            } else {
                let mut units = [0; 2];
                for unit in ch.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            out
        })
}

fn double_quoted(secret: &str) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

fn single_quoted(secret: &str) -> String {
    secret.replace('\'', "'\\''")
}

fn ansi_c(secret: &str, escaped: fn(char) -> bool) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        match ch {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\E"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            ch if escaped(ch) => {
                for byte in ch.to_string().bytes() {
                    let _ = write!(out, "\\{byte:03o}");
                }
            }
            ch => out.push(ch),
        }
        out
    })
}

fn ansi_c_ascii(secret: &str) -> String {
    ansi_c(secret, |ch| ch.is_ascii_control())
}

fn ansi_c_printf(secret: &str) -> String {
    ansi_c(secret, char::is_control)
}

fn printf_quoted(secret: &str) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        if ch.is_ascii() && !ch.is_ascii_alphanumeric() && !"#%+-./:=@_~".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

impl Redactor {
    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        let secrets = env.iter().filter(|(name, value)| {
            let upper = name.to_ascii_uppercase();
            value.len() >= MIN_SECRET_LEN && SECRET_SUFFIXES.iter().any(|s| upper.ends_with(s))
        });
        let forms: [fn(&str) -> String; 12] = [
            str::to_string,
            json_escaped,
            json_ascii,
            csv_quoted,
            markdown_escaped,
            tsv_escaped,
            compact_escaped,
            double_quoted,
            single_quoted,
            ansi_c_ascii,
            ansi_c_printf,
            printf_quoted,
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

    pub fn json(&self, value: &mut serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => match self.text(text) {
                Cow::Owned(clean) => {
                    *text = clean;
                    true
                }
                Cow::Borrowed(_) => false,
            },
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |changed, item| self.json(item) | changed),
            Value::Object(map) => {
                let mut changed = false;
                for (key, mut item) in std::mem::take(map) {
                    changed |= self.json(&mut item);
                    let clean = self.text(&key);
                    changed |= matches!(clean, Cow::Owned(_));
                    map.insert(clean.into_owned(), item);
                }
                changed
            }
            Value::Number(number) => {
                let masked = self.masks(&number.to_string());
                if masked {
                    *value = Value::String(MASK.to_string());
                }
                masked
            }
            Value::Null | Value::Bool(_) => false,
        }
    }

    pub fn json_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(mut value) => {
                if self.json(&mut value) || self.masks(text) {
                    Cow::Owned(value.to_string())
                } else {
                    Cow::Borrowed(text)
                }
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
    fn json_without_a_secret_keeps_its_original_text() {
        let r = redactor();
        let original = r#"{"b":1,"a":18446744073709551617}"#;
        assert_eq!(r.json_text(original), original);
        assert!(matches!(r.json_text(original), Cow::Borrowed(_)));
    }

    #[test]
    fn json_whose_number_text_holds_a_secret_never_comes_back_verbatim() {
        let r = Redactor::from_env(&BTreeMap::from([(
            "DB_PASSWORD".into(),
            "18446744073709551617".into(),
        )]));
        assert!(!r.json_text(r#"{"a":18446744073709551617}"#).contains("18446744073709551617"));
    }

    fn masked_when_written_as(secret: &str, written: &[&str]) {
        let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
        for form in written {
            assert_eq!(r.text(&format!("x={form};")), "x=[REDACTED];", "{form}");
            assert_eq!(
                r.bytes(format!("x={form};").into_bytes()),
                b"x=[REDACTED];",
                "{form}"
            );
        }
    }

    #[test]
    fn a_secret_is_masked_in_the_quoting_the_shell_writes_it_in() {
        masked_when_written_as(
            "ab$cd`ef\"gh!ij'kl mn\\op",
            &[
                r#"ab\$cd\`ef\"gh!ij'kl mn\\op"#,
                r#"ab$cd`ef"gh!ij'\''kl mn\op"#,
                r#"ab\$cd\`ef\"gh\!ij\'kl\ mn\\op"#,
            ],
        );
        masked_when_written_as(
            "ab\tcd'ef\\gh\u{1}ij\u{80}k",
            &[
                "ab\\tcd\\'ef\\\\gh\\001ij\u{80}k",
                "ab\\tcd\\'ef\\\\gh\\001ij\\302\\200k",
            ],
        );
        masked_when_written_as(
            "stra\u{df}e-\u{1f600}-secret",
            &["stra\\u00dfe-\\ud83d\\ude00-secret"],
        );
        masked_when_written_as("line-one\nline-two\\x", &["line-one\\nline-two\\x"]);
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
