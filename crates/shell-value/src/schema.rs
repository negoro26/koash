use std::borrow::Cow;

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
pub struct Schema(Cow<'static, [Column]>);

impl Schema {
    pub const fn empty() -> Self {
        Schema(Cow::Borrowed(&[]))
    }

    pub const fn of(columns: &'static [Column]) -> Self {
        Schema(Cow::Borrowed(columns))
    }

    pub fn named<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Self {
        Schema(Cow::Owned(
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
        &self.0
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.iter().map(Column::name)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|c| c.name() == name)
    }

    pub fn text_column(&self) -> Option<usize> {
        self.0.iter().position(Column::is_text)
    }

    pub fn project(&self, cols: &[usize]) -> Self {
        Schema(Cow::Owned(
            cols.iter()
                .map(|&col| Column {
                    text: false,
                    detail: false,
                    ..self.0[col].clone()
                })
                .collect(),
        ))
    }
}

impl From<Vec<Column>> for Schema {
    fn from(columns: Vec<Column>) -> Self {
        Schema(Cow::Owned(columns))
    }
}
