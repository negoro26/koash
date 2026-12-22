use std::io::{BufRead, BufReader, Read};
use std::ops::ControlFlow;

use shell_core::value::{Code, StructuredDiagnostic};

use crate::protocol::{diag, io_err};

pub(crate) const MAX_FRAME: usize = 16 * 1024 * 1024;
const RETAINED_FRAME: usize = 1024 * 1024;
const READ_BUFFER: usize = 64 * 1024;

enum Frame {
    Request,
    Oversize,
    End,
}

fn read_frame<R: BufRead>(reader: &mut R, frame: &mut Vec<u8>) -> std::io::Result<Frame> {
    frame.clear();
    let mut oversize = false;
    let mut seen = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(match (seen, oversize) {
                (false, _) => Frame::End,
                (true, true) => Frame::Oversize,
                (true, false) => Frame::Request,
            });
        }
        seen = true;
        let end = chunk.iter().position(|&b| b == b'\n');
        let take = end.unwrap_or(chunk.len());
        if !oversize {
            if frame.len() + take > MAX_FRAME {
                oversize = true;
                *frame = Vec::new();
            } else {
                frame.extend_from_slice(&chunk[..take]);
            }
        }
        reader.consume(end.map_or(take, |at| at + 1));
        if end.is_some() {
            return Ok(if oversize {
                Frame::Oversize
            } else {
                Frame::Request
            });
        }
    }
}

fn text(frame: &[u8]) -> Option<Result<&str, StructuredDiagnostic>> {
    let parsed = match std::str::from_utf8(frame) {
        Ok(text) => text.trim(),
        Err(e) => {
            return Some(Err(diag(
                Code::RpcParse,
                format!("request is not valid UTF-8: {e}"),
            )));
        }
    };
    (!parsed.is_empty()).then_some(Ok(parsed))
}

pub(crate) fn parse_request<T: serde::de::DeserializeOwned>(
    line: Result<&str, StructuredDiagnostic>,
) -> Result<T, StructuredDiagnostic> {
    serde_json::from_str(line?).map_err(|e| diag(Code::RpcParse, e.to_string()))
}

pub(crate) struct Arrival<'a> {
    pub line: Result<&'a str, StructuredDiagnostic>,
    pub raw: &'a [u8],
    pub drained: bool,
    pub blank: bool,
}

pub(crate) fn requests<R: Read>(
    source: R,
    mut visit: impl FnMut(Arrival) -> ControlFlow<()>,
) -> Result<(), StructuredDiagnostic> {
    let mut reader = BufReader::with_capacity(READ_BUFFER, source);
    let mut frame = Vec::new();
    loop {
        let line = match read_frame(&mut reader, &mut frame).map_err(io_err(Code::RpcRead))? {
            Frame::End => return Ok(()),
            Frame::Oversize => Some(Err(diag(
                Code::RpcFrame,
                format!("request frame exceeds {MAX_FRAME} bytes"),
            ))),
            Frame::Request => Some(text(&frame).unwrap_or(Ok(""))),
        };
        if let Some(line) = line
            && visit(Arrival {
                blank: matches!(line, Ok("")),
                line,
                raw: &frame,
                drained: !reader.buffer().contains(&b'\n'),
            })
            .is_break()
        {
            return Ok(());
        }
        if frame.capacity() > RETAINED_FRAME {
            frame = Vec::new();
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/frame.rs"]
mod tests;
