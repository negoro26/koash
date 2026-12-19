use super::cell::{Cell, span};
use super::line::{Line, Verbatim};
use super::typed::{FileMode, OrBlank, UnixTime};
use super::{ColType, Column, Datum, RecordBatch, Schema};

pub trait CellValue {
    const TYPE: ColType = ColType::Any;

    fn put(&self, row: &mut RowSink<'_>);
}

impl CellValue for &str {
    fn put(&self, row: &mut RowSink<'_>) {
        row.put_str(self);
    }
}

impl CellValue for Line<'_> {
    fn put(&self, row: &mut RowSink<'_>) {
        row.put_line(self);
    }
}
impl CellValue for u64 {
    fn put(&self, row: &mut RowSink<'_>) {
        row.put(Datum::UInt(*self));
    }
}
impl CellValue for bool {
    fn put(&self, row: &mut RowSink<'_>) {
        row.put(Datum::Bool(*self));
    }
}
impl CellValue for UnixTime {
    const TYPE: ColType = ColType::Timestamp;

    fn put(&self, row: &mut RowSink<'_>) {
        row.put(Datum::Time(*self));
    }
}
impl CellValue for FileMode {
    const TYPE: ColType = ColType::Mode;

    fn put(&self, row: &mut RowSink<'_>) {
        row.put(Datum::Mode(*self));
    }
}
impl<T: CellValue> CellValue for Option<T> {
    const TYPE: ColType = T::TYPE;

    fn put(&self, row: &mut RowSink<'_>) {
        match self {
            Some(value) => value.put(row),
            None => row.put(Datum::Null),
        }
    }
}
impl<T: CellValue> CellValue for OrBlank<T> {
    const TYPE: ColType = T::TYPE;

    fn put(&self, row: &mut RowSink<'_>) {
        match &self.0 {
            Some(value) => value.put(row),
            None => row.put_str(""),
        }
    }
}

pub trait Record {
    const COLUMNS: &'static [Column];
    fn write(&self, row: &mut RowSink<'_>);
}

#[macro_export]
macro_rules! record {
    ($vis:vis struct $name:ident<$life:lifetime> { $($(#[$mark:ident])? $field:ident: $ty:ty),+ $(,)? }) => {
        $vis struct $name<$life> {
            $(pub $field: $ty),+
        }

        impl<$life> $crate::value::Record for $name<$life> {
            const COLUMNS: &'static [$crate::value::Column] =
                &[$($crate::value::Column::typed(stringify!($field), <$ty as $crate::value::CellValue>::TYPE)$(.$mark())?),+];

            fn write(&self, row: &mut $crate::value::RowSink<'_>) {
                $($crate::value::CellValue::put(&self.$field, row);)+
            }
        }
    };
}

pub struct Rows {
    schema: Schema,
    cells: Vec<Cell>,
    text: String,
    verbatim: Verbatim,
    ncols: usize,
    typed: bool,
}

impl Rows {
    pub fn new(schema: Schema) -> Self {
        Self::with_capacity(schema, 0)
    }

    pub fn with_capacity(schema: Schema, rows: usize) -> Self {
        let ncols = schema.len();
        let typed = schema.columns().iter().any(|c| c.ty() != ColType::Any);
        Self {
            cells: Vec::with_capacity(rows * ncols),
            schema,
            text: String::new(),
            verbatim: Verbatim::default(),
            ncols,
            typed,
        }
    }

    pub fn of<R: Record>(rows: usize) -> Self {
        Self::with_capacity(Schema::of(R::COLUMNS), rows)
    }

    pub fn push<R: Record>(&mut self, row: &R) {
        self.push_with(|sink| row.write(sink));
    }

    pub fn push_with(&mut self, fill: impl FnOnce(&mut RowSink<'_>)) {
        let ncols = self.ncols;
        let start = self.cells.len();
        let mut sink = RowSink {
            rows: self,
            start,
            col: 0,
        };
        fill(&mut sink);
        self.cells.resize(start + ncols, Cell::Null);
    }

    fn append(&mut self, s: &str) -> (u32, u64) {
        let mut end = s.len().min(u32::MAX as usize);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let off = self.text.len() as u64;
        self.text.push_str(&s[..end]);
        (end as u32, off)
    }

    pub fn finish(self) -> RecordBatch {
        RecordBatch::from_parts(self.schema, self.cells, self.text, self.verbatim)
    }

    pub fn finish_or_empty(self) -> RecordBatch {
        if self.cells.is_empty() {
            RecordBatch::empty()
        } else {
            self.finish()
        }
    }
}

pub struct RowSink<'b> {
    rows: &'b mut Rows,
    start: usize,
    col: usize,
}

impl RowSink<'_> {
    pub fn put(&mut self, datum: Datum<'_>) {
        match datum {
            Datum::Null => self.push(Cell::Null),
            Datum::Bool(b) => self.push(Cell::Bool(b)),
            Datum::Int(n) => self.push(Cell::Int(n)),
            Datum::Float(n) => self.push(Cell::Float(n)),
            Datum::Str(s) => self.put_str(s),
            Datum::UInt(n) => match self.ty() {
                ColType::Any => self.push(Cell::UInt(n)),
                _ => self.put_str(&n.to_string()),
            },
            Datum::Time(time) => match self.ty() {
                ColType::Timestamp => self.push(Cell::UInt(time.0)),
                _ => self.put_str(&time.to_string()),
            },
            Datum::Mode(mode) => match self.ty() {
                ColType::Mode => self.push(Cell::UInt(u64::from(mode.0))),
                _ => self.put_str(&mode.to_string()),
            },
            Datum::Json(s) => {
                let (len, off) = self.rows.append(s);
                self.push(Cell::Json { len, off });
            }
        }
    }

    pub fn put_str(&mut self, s: &str) {
        let cell = match self.above() {
            Some(Cell::Str { len, off }) if span(&self.rows.text, len, off) == s => {
                Cell::Str { len, off }
            }
            _ => {
                let (len, off) = self.rows.append(s);
                Cell::Str { len, off }
            }
        };
        self.push(cell);
    }

    pub fn put_line(&mut self, line: &Line<'_>) {
        let (len, off) = self.rows.append(line.text());
        let lossy = match line.body_if_lossy() {
            Some(body) => {
                self.rows.verbatim.push(off, body);
                true
            }
            None => false,
        };
        self.push(Cell::Line {
            len,
            off,
            end: line.end(),
            lossy,
        });
    }

    fn ty(&self) -> ColType {
        if !self.rows.typed {
            return ColType::Any;
        }
        let column = self.rows.schema.columns().get(self.col);
        column.map_or(ColType::Any, Column::ty)
    }

    fn above(&self) -> Option<Cell> {
        if self.col >= self.rows.ncols {
            return None;
        }
        let at = (self.start + self.col).checked_sub(self.rows.ncols)?;
        self.rows.cells.get(at).copied()
    }

    fn push(&mut self, cell: Cell) {
        if self.col < self.rows.ncols {
            self.rows.cells.push(cell);
        }
        self.col += 1;
    }
}
