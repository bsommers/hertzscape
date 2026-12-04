//! SigMF recordings: `sigmf:/x.sigmf-meta` with its sibling `x.sigmf-data`.

use std::path::{Path, PathBuf};

use sa_core::{SourceError, SourceKind, limits};
use serde_json::Value;

use crate::raw::{RawSource, SampleFormat};

#[derive(Clone, Debug, PartialEq)]
pub struct SigmfMeta {
    pub format: SampleFormat,
    pub sample_rate: f64,
    pub center_hz: f64,
}

/// Maps a `core:datatype` to a sample format. Only the little-endian (or byte) types Hertzscape
/// reads are accepted; everything else is `Unsupported`.
pub fn datatype(dt: &str) -> Result<SampleFormat, SourceError> {
    Ok(match dt {
        "cf32_le" => SampleFormat::Cf32,
        "ci16_le" => SampleFormat::Cs16,
        "ci8" => SampleFormat::Cs8,
        "cu8" => SampleFormat::Cu8,
        "rf32_le" => SampleFormat::F32,
        "ri16_le" => SampleFormat::S16,
        other => {
            return Err(SourceError::Unsupported(format!(
                "sigmf core:datatype {other:?}"
            )));
        }
    })
}

/// Parses SigMF metadata JSON (caller has already bounded its size).
pub fn parse_meta(bytes: &[u8]) -> Result<SigmfMeta, SourceError> {
    if bytes.len() > limits::MAX_SIGMF_META {
        return Err(SourceError::Limit {
            what: "sigmf meta bytes",
            got: bytes.len() as u64,
            max: limits::MAX_SIGMF_META as u64,
        });
    }
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|e| SourceError::Malformed(format!("sigmf meta JSON: {e}")))?;
    let global = v
        .get("global")
        .and_then(Value::as_object)
        .ok_or_else(|| SourceError::Malformed("sigmf: missing \"global\" object".into()))?;
    let dt = global
        .get("core:datatype")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Malformed("sigmf: missing core:datatype".into()))?;
    let format = datatype(dt)?;
    if let Some(n) = global.get("core:num_channels").and_then(Value::as_u64)
        && n != 1
    {
        return Err(SourceError::Unsupported(format!(
            "sigmf core:num_channels {n}"
        )));
    }
    let fs = global
        .get("core:sample_rate")
        .and_then(Value::as_f64)
        .ok_or_else(|| SourceError::Malformed("sigmf: missing core:sample_rate".into()))?;
    let fs = crate::uri::check_rate(fs)?;
    let fc = v
        .get("captures")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("core:frequency"))
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .unwrap_or(0.0);
    Ok(SigmfMeta {
        format,
        sample_rate: fs,
        center_hz: fc,
    })
}

/// Opens `x.sigmf-meta` + `x.sigmf-data`. The meta file length is checked against
/// `limits::MAX_SIGMF_META` before it is read (I-09).
pub fn open(meta_path: &Path) -> Result<RawSource, SourceError> {
    let len = std::fs::metadata(meta_path)?.len();
    if len > limits::MAX_SIGMF_META as u64 {
        return Err(SourceError::Limit {
            what: "sigmf meta bytes",
            got: len,
            max: limits::MAX_SIGMF_META as u64,
        });
    }
    use std::io::Read;
    let mut bytes = Vec::with_capacity(len as usize);
    std::fs::File::open(meta_path)?
        .take(limits::MAX_SIGMF_META as u64 + 1)
        .read_to_end(&mut bytes)?;
    let meta = parse_meta(&bytes)?;
    let data = data_path(meta_path)?;
    if !data.is_file() {
        return Err(SourceError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("sigmf data file {} not found", data.display()),
        )));
    }
    crate::open_raw_file(
        &data,
        meta.format,
        meta.sample_rate,
        meta.center_hz,
        0,
        None,
        SourceKind::File,
        &format!("sigmf:{}", meta_path.display()),
    )
}

fn data_path(meta: &Path) -> Result<PathBuf, SourceError> {
    let name = meta
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SourceError::Malformed("sigmf: bad meta path".into()))?;
    let stem = name.strip_suffix(".sigmf-meta").ok_or_else(|| {
        SourceError::Malformed(format!("sigmf: {name:?} does not end in .sigmf-meta"))
    })?;
    Ok(meta.with_file_name(format!("{stem}.sigmf-data")))
}
