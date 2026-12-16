use std::fmt::{Display, Write as _};

use crate::typed::{FileMode, ShortText, UnixTime};

#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Datum<'a> {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(&'a str),
    Json(&'a str),
    Time(UnixTime),
    Mode(FileMode),
}

impl<'a> Datum<'a> {
    pub fn is_null(&self) -> bool {
        matches!(self, Datum::Null)
    }

    pub fn as_str(&self) -> Option<&'a str> {
        match *self {
            Datum::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn short_text(&self) -> Option<ShortText> {
        match *self {
            Datum::Time(time) => Some(time.text()),
            Datum::Mode(mode) => Some(mode.text()),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Datum::Int(n) => Some(n as f64),
            Datum::UInt(n) => Some(n as f64),
            Datum::Float(n) => Some(n),
            _ => None,
        }
    }

    pub fn text<'s>(&self, scratch: &'s mut String) -> &'s str
    where
        'a: 's,
    {
        match *self {
            Datum::Null => "",
            Datum::Bool(true) => "true",
            Datum::Bool(false) => "false",
            Datum::Str(s) | Datum::Json(s) => s,
            Datum::Int(n) => format_into(scratch, &n),
            Datum::UInt(n) => format_into(scratch, &n),
            Datum::Float(n) => format_into(scratch, &n),
            Datum::Time(time) => set_text(scratch, time.text().as_str()),
            Datum::Mode(mode) => set_text(scratch, mode.text().as_str()),
        }
    }
}

fn format_into<'s>(scratch: &'s mut String, value: &impl Display) -> &'s str {
    scratch.clear();
    let _ = write!(scratch, "{value}");
    scratch
}

fn set_text<'s>(scratch: &'s mut String, text: &str) -> &'s str {
    scratch.clear();
    scratch.push_str(text);
    scratch
}
