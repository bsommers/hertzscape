//! `--start/--end` (seconds) for file sources: the CLI's transport (surfaces.md "Pause/resume/seek").
//! Seeks to `--start`, stops at `--end`; both must lie within the source's known duration.

use clap::Args;
use sa_core::Source;

use crate::CliError;

#[derive(Args, Clone, Copy, Debug, Default)]
pub struct Span {
    /// Start offset in seconds (file sources: seeks there first).
    #[arg(long)]
    pub start: Option<f64>,
    /// End offset in seconds (stop reading there).
    #[arg(long)]
    pub end: Option<f64>,
}

impl Span {
    /// Checks the flags alone (before any source is opened).
    pub fn validate(&self) -> Result<(), CliError> {
        for (name, v) in [("--start", self.start), ("--end", self.end)] {
            if let Some(v) = v
                && !(v.is_finite() && v >= 0.0)
            {
                return Err(CliError::Usage(format!(
                    "{name} {v} must be a finite time >= 0 s"
                )));
            }
        }
        if let (Some(s), Some(e)) = (self.start, self.end)
            && s >= e
        {
            return Err(CliError::Usage(format!(
                "--start {s} must be before --end {e}"
            )));
        }
        Ok(())
    }

    /// Validates against the opened source, seeks to `--start`, and returns the number of
    /// seconds to read (`end - start`) when `--end` is set.
    pub fn apply(&self, src: &mut dyn Source, uri: &str) -> Result<Option<f64>, CliError> {
        self.validate()?;
        if self.start.is_none() && self.end.is_none() {
            return Ok(None);
        }
        let info = src.info().clone();
        let Some(dur) = info.duration_s else {
            return Err(CliError::Usage(format!(
                "--start/--end need a file source with a known duration; {uri} has none"
            )));
        };
        let start = self.start.unwrap_or(0.0);
        for (name, v) in [("--start", self.start), ("--end", self.end)] {
            if let Some(v) = v
                && v > dur + 1e-9
            {
                return Err(CliError::Usage(format!(
                    "{name} {v} is past the end of {uri} ({dur:.3} s)"
                )));
            }
        }
        if start >= dur {
            return Err(CliError::Usage(format!(
                "--start {start} is at or past the end of {uri} ({dur:.3} s)"
            )));
        }
        if start > 0.0 {
            if !info.seekable {
                return Err(CliError::Usage(format!("--start: {uri} is not seekable")));
            }
            src.seek(start)
                .map_err(|e| CliError::rt(format!("{uri}: seek {start} s: {e}")))?;
        }
        Ok(self.end.map(|e| e - start))
    }
}
