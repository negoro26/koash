use std::borrow::Cow;

use super::{RecordBatch, Redactor};

pub type TextForm = fn(&RecordBatch, &mut Vec<u8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColType {
    Any,
    Timestamp,
    Mode,
}

#[derive(Debug, Clone)]
pub struct Column {
    name: Cow<'static, str>,
    ty: ColType,
    text: bool,
    detail: bool,
}

impl Column {
    pub const fn new(name: &'static str) -> Self {
        Self::typed(name, ColType::Any)
    }

    pub const fn typed(name: &'static str, ty: ColType) -> Self {
        Column {
            name: Cow::Borrowed(name),
            ty,
            text: false,
            detail: false,
        }
    }

    pub const fn text(mut self) -> Self {
        self.text = true;
        self
    }

    pub fn unmarked(mut self) -> Self {
        self.text = false;
        self
    }

    pub const fn detail(mut self) -> Self {
        self.detail = true;
        self
    }

    pub fn is_text(&self) -> bool {
        self.text
    }

    pub fn is_detail(&self) -> bool {
        self.detail
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn ty(&self) -> ColType {
        self.ty
    }
}

impl PartialEq for Column {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Column {}

#[derive(Debug, Clone)]
pub struct Schema {
    columns: Cow<'static, [Column]>,
    text_form: Option<TextForm>,
}

impl Schema {
    const fn with(columns: Cow<'static, [Column]>) -> Self {
        Schema {
            columns,
            text_form: None,
        }
    }

    pub const fn empty() -> Self {
        Self::with(Cow::Borrowed(&[]))
    }

    pub const fn of(columns: &'static [Column]) -> Self {
        Self::with(Cow::Borrowed(columns))
    }

    pub const fn with_text_form(mut self, form: TextForm) -> Self {
        self.text_form = Some(form);
        self
    }

    pub fn text_form(&self) -> Option<TextForm> {
        self.text_form
    }

    pub fn named<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Self {
        Self::with(Cow::Owned(
            names
                .into_iter()
                .map(|name| Column {
                    name: Cow::Owned(name.as_ref().to_owned()),
                    ..Column::new("")
                })
                .collect(),
        ))
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub(crate) fn len(&self) -> usize {
        self.columns.len()
    }

    pub fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.columns.iter().map(Column::name)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name() == name)
    }

    pub fn text_column(&self) -> Option<usize> {
        self.columns.iter().position(Column::is_text)
    }

    pub(crate) fn redact_names(&mut self, redactor: &Redactor) {
        if !self.columns.iter().any(|c| redactor.masks(c.name())) {
            return;
        }
        for column in self.columns.to_mut() {
            if let Cow::Owned(clean) = redactor.text(&column.name) {
                column.name = Cow::Owned(clean);
            }
        }
    }

    pub fn project(&self, cols: &[usize]) -> Self {
        Self::with(Cow::Owned(
            cols.iter()
                .map(|&col| Column {
                    text: false,
                    detail: false,
                    ..self.columns[col].clone()
                })
                .collect(),
        ))
    }
}

impl From<Vec<Column>> for Schema {
    fn from(columns: Vec<Column>) -> Self {
        Self::with(Cow::Owned(columns))
    }
}
