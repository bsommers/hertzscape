//! Numeric CSV columns as real samples: `csv:/x.csv?col=N|name[,N|name..]&fs=`.
//!
//! Columns are 0-based indices or header names. A header row is detected when the first
//! non-empty line has a non-numeric field in a selected column. Separators: `,` `;` or tab.
//! Lines are capped at [`MAX_LINE`] bytes; every error names its 1-based line number.

use std::io::{BufRead, BufReader};

use sa_core::{Block, Samples, Source, SourceError, SourceInfo, SourceKind};

use crate::{MAX_BLOCK_SAMPLES, MAX_CHANNELS, t0_ns, uri::Uri};

/// Longest accepted line, in bytes (I-05).
pub const MAX_LINE: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColSpec {
    Index(usize),
    Name(String),
}

impl ColSpec {
    fn parse_list(s: &str) -> Vec<ColSpec> {
        s.split(',')
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .map(|c| match c.parse::<usize>() {
                Ok(i) => ColSpec::Index(i),
                Err(_) => ColSpec::Name(c.to_string()),
            })
            .collect()
    }
}

pub struct CsvSource {
    reader: Box<dyn BufRead + Send>,
    cols: Vec<usize>,
    info: SourceInfo,
    line_no: u64,
    line: Vec<u8>,
    /// First data line, read while resolving the header.
    held: Option<(u64, Vec<f32>)>,
    seq: u64,
    pos: u64,
    eof: bool,
}

fn line_err(line: u64, msg: impl std::fmt::Display) -> SourceError {
    SourceError::Malformed(format!("csv line {line}: {msg}"))
}

fn split_fields(line: &str) -> Vec<&str> {
    let sep = if line.contains(',') {
        ','
    } else if line.contains(';') {
        ';'
    } else {
        '\t'
    };
    line.split(sep)
        .map(|f| f.trim().trim_matches('"'))
        .collect()
}

impl CsvSource {
    pub fn from_uri(u: &mut Uri) -> Result<Self, SourceError> {
        let path = u.path()?;
        let cols = ColSpec::parse_list(&u.str("col").unwrap_or_else(|| "0".into()));
        let fs = u.sample_rate("fs", Some(1.0))?;
        u.finish()?;
        let f = std::fs::File::open(&path)?;
        Self::new(
            Box::new(BufReader::new(f)),
            &cols,
            fs,
            format!("csv:{}", path.display()),
        )
    }

    /// Builds a CSV source over any reader (in-memory readers in tests).
    pub fn new(
        reader: Box<dyn BufRead + Send>,
        cols: &[ColSpec],
        fs: f64,
        id: String,
    ) -> Result<Self, SourceError> {
        let fs = crate::uri::check_rate(fs)?;
        if cols.is_empty() || cols.len() > MAX_CHANNELS as usize {
            return Err(SourceError::Malformed(format!(
                "csv: need 1..={MAX_CHANNELS} columns, got {}",
                cols.len()
            )));
        }
        let mut s = Self {
            reader,
            cols: Vec::new(),
            info: SourceInfo {
                id,
                kind: SourceKind::File,
                sample_rate: fs,
                center_hz: 0.0,
                channels: cols.len() as u16,
                complex: false,
                seekable: false,
                duration_s: None,
            },
            line_no: 0,
            line: Vec::new(),
            held: None,
            seq: 0,
            pos: 0,
            eof: false,
        };
        // Resolve columns against the first non-empty line (header or data).
        if !s.next_line()? {
            s.eof = true;
            s.cols = cols
                .iter()
                .map(|c| match c {
                    ColSpec::Index(i) => Ok(*i),
                    ColSpec::Name(n) => Err(SourceError::Malformed(format!(
                        "csv: no header for column {n:?}"
                    ))),
                })
                .collect::<Result<_, _>>()?;
            return Ok(s);
        }
        let ln = s.line_no;
        let text = std::str::from_utf8(&s.line)
            .map_err(|_| line_err(ln, "not UTF-8"))?
            .to_string();
        let fields = split_fields(&text);
        let has_names = cols.iter().any(|c| matches!(c, ColSpec::Name(_)));
        let is_header = has_names
            || cols.iter().any(|c| {
                matches!(c, ColSpec::Index(i) if fields.get(*i).is_some_and(|f| f.parse::<f64>().is_err()))
            });
        let mut idx = Vec::with_capacity(cols.len());
        for c in cols {
            idx.push(match c {
                ColSpec::Index(i) => *i,
                ColSpec::Name(n) => fields
                    .iter()
                    .position(|f| f == n)
                    .ok_or_else(|| line_err(ln, format!("header has no column {n:?}")))?,
            });
        }
        s.cols = idx;
        if !is_header {
            let row = s.parse_row(&text, ln)?;
            s.held = Some((ln, row));
        }
        Ok(s)
    }

    /// Reads the next non-empty line into `self.line` (without the terminator).
    fn next_line(&mut self) -> Result<bool, SourceError> {
        loop {
            self.line.clear();
            self.line_no += 1;
            let ln = self.line_no;
            let mut got_any = false;
            loop {
                let buf = self.reader.fill_buf()?;
                if buf.is_empty() {
                    break;
                }
                got_any = true;
                let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
                    Some(i) => (&buf[..i], i + 1),
                    None => (buf, buf.len()),
                };
                if self.line.len() + chunk.len() > MAX_LINE {
                    return Err(line_err(ln, format!("line longer than {MAX_LINE} bytes")));
                }
                self.line.extend_from_slice(chunk);
                let hit_nl = done > chunk.len();
                self.reader.consume(done);
                if hit_nl {
                    break;
                }
            }
            if !got_any {
                return Ok(false);
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            if self.line.iter().any(|b| !b.is_ascii_whitespace()) && !self.line.starts_with(b"#") {
                return Ok(true);
            }
        }
    }

    fn parse_row(&self, text: &str, ln: u64) -> Result<Vec<f32>, SourceError> {
        let fields = split_fields(text);
        self.cols
            .iter()
            .map(|&i| {
                let f = fields.get(i).ok_or_else(|| {
                    line_err(
                        ln,
                        format!("row has {} fields, column {i} missing", fields.len()),
                    )
                })?;
                f.parse::<f64>()
                    .map(|v| v as f32)
                    .map_err(|_| line_err(ln, format!("column {i} value {f:?} is not a number")))
            })
            .collect()
    }

    fn next_row(&mut self) -> Result<Option<Vec<f32>>, SourceError> {
        if let Some((_, row)) = self.held.take() {
            return Ok(Some(row));
        }
        if self.eof || !self.next_line()? {
            self.eof = true;
            return Ok(None);
        }
        let ln = self.line_no;
        let text = std::str::from_utf8(&self.line).map_err(|_| line_err(ln, "not UTF-8"))?;
        self.parse_row(text, ln).map(Some)
    }
}

impl Source for CsvSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        let n = max_samples.clamp(1, MAX_BLOCK_SAMPLES);
        let ch = self.cols.len();
        let mut data = Vec::with_capacity(n.min(65_536) * ch);
        let mut frames = 0;
        while frames < n {
            match self.next_row()? {
                Some(row) => data.extend_from_slice(&row),
                None => break,
            }
            frames += 1;
        }
        if frames == 0 {
            return Ok(None);
        }
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(self.pos, self.info.sample_rate),
            sample_rate: self.info.sample_rate,
            center_hz: 0.0,
            samples: Samples::Real {
                channels: ch as u16,
                data,
            },
        };
        self.seq += 1;
        self.pos += frames as u64;
        Ok(Some(block))
    }
}
