//! Source URI parsing: `scheme:target?key=value&key=value`.

use sa_core::{SourceError, limits};

/// A parsed source URI. Query parameters must all be consumed (see [`Uri::finish`]) so typos
/// such as `fz=` instead of `fs=` are reported rather than silently ignored.
#[derive(Debug, Clone)]
pub struct Uri {
    pub scheme: String,
    pub target: String,
    params: Vec<(String, String, bool)>,
}

impl Uri {
    pub fn parse(uri: &str) -> Result<Self, SourceError> {
        let (scheme, rest) = uri
            .split_once(':')
            .ok_or_else(|| SourceError::Malformed(format!("source URI {uri:?} has no scheme")))?;
        let (target, query) = match rest.split_once('?') {
            Some((t, q)) => (t, q),
            None => (rest, ""),
        };
        let mut params = Vec::new();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = percent_decode(k)?;
            if params
                .iter()
                .any(|(pk, _, _): &(String, String, bool)| *pk == k)
            {
                return Err(SourceError::Malformed(format!("duplicate parameter {k:?}")));
            }
            params.push((k, percent_decode(v)?, false));
        }
        Ok(Self {
            scheme: scheme.to_ascii_lowercase(),
            target: percent_decode(target)?,
            params,
        })
    }

    /// Target interpreted as a filesystem path (`file:///x` and `file:/x` both give `/x`).
    pub fn path(&self) -> Result<std::path::PathBuf, SourceError> {
        let t = self.target.strip_prefix("//").unwrap_or(&self.target);
        if t.is_empty() {
            return Err(SourceError::Malformed(format!(
                "{}: missing path",
                self.scheme
            )));
        }
        Ok(std::path::PathBuf::from(t))
    }

    pub fn str(&mut self, key: &str) -> Option<String> {
        self.params.iter_mut().find(|(k, _, _)| k == key).map(|p| {
            p.2 = true;
            p.1.clone()
        })
    }

    pub fn f64(&mut self, key: &str) -> Result<Option<f64>, SourceError> {
        match self.str(key) {
            None => Ok(None),
            Some(v) => parse_num(&v).map(Some).ok_or_else(|| {
                SourceError::Malformed(format!("parameter {key}={v:?} is not a number"))
            }),
        }
    }

    pub fn u64(&mut self, key: &str) -> Result<Option<u64>, SourceError> {
        match self.f64(key)? {
            None => Ok(None),
            Some(v) if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v < 1.8e19 => {
                Ok(Some(v as u64))
            }
            Some(v) => Err(SourceError::Malformed(format!(
                "parameter {key}={v} must be a non-negative integer"
            ))),
        }
    }

    /// Sample rate parameter: finite, > 0, <= `limits::MAX_SAMPLE_RATE`.
    pub fn sample_rate(&mut self, key: &str, default: Option<f64>) -> Result<f64, SourceError> {
        let fs = match (self.f64(key)?, default) {
            (Some(v), _) => v,
            (None, Some(d)) => d,
            (None, None) => {
                return Err(SourceError::Malformed(format!(
                    "{}: missing required parameter {key}=",
                    self.scheme
                )));
            }
        };
        check_rate(fs)
    }

    /// Fails if any parameter was not consumed by the source.
    pub fn finish(&self) -> Result<(), SourceError> {
        if let Some((k, _, _)) = self.params.iter().find(|p| !p.2) {
            return Err(SourceError::Malformed(format!(
                "{}: unknown parameter {k:?}",
                self.scheme
            )));
        }
        Ok(())
    }
}

pub fn check_rate(fs: f64) -> Result<f64, SourceError> {
    if !fs.is_finite() || fs <= 0.0 {
        return Err(SourceError::Malformed(format!(
            "sample rate {fs} must be > 0"
        )));
    }
    if fs > limits::MAX_SAMPLE_RATE {
        return Err(SourceError::Limit {
            what: "sample_rate",
            got: fs as u64,
            max: limits::MAX_SAMPLE_RATE as u64,
        });
    }
    Ok(fs)
}

/// Parses `2.4e6`, `2400k`, `2.4M`, `1G`.
pub fn parse_num(s: &str) -> Option<f64> {
    let s = s.trim();
    let (body, mult) = match s.chars().last()? {
        'k' | 'K' => (&s[..s.len() - 1], 1e3),
        'M' => (&s[..s.len() - 1], 1e6),
        'G' => (&s[..s.len() - 1], 1e9),
        _ => (s, 1.0),
    };
    let v: f64 = body.parse().ok()?;
    let v = v * mult;
    v.is_finite().then_some(v)
}

fn percent_decode(s: &str) -> Result<String, SourceError> {
    if !s.contains('%') && !s.contains('+') {
        return Ok(s.to_string());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = b
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| {
                        SourceError::Malformed(format!("bad percent escape in {s:?}"))
                    })?;
                out.push(hex);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| SourceError::Malformed(format!("non-UTF-8 escape in {s:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scheme_target_query() {
        let mut u = Uri::parse("iq:/x.cu8?fs=2.4M&fc=100e6").unwrap();
        assert_eq!(u.scheme, "iq");
        assert_eq!(u.path().unwrap(), std::path::PathBuf::from("/x.cu8"));
        assert_eq!(u.f64("fs").unwrap(), Some(2.4e6));
        assert_eq!(u.f64("fc").unwrap(), Some(100e6));
        u.finish().unwrap();
    }

    #[test]
    fn unknown_and_duplicate_params_rejected() {
        let u = Uri::parse("gen:sine?fz=1").unwrap();
        assert!(u.finish().is_err());
        assert!(Uri::parse("gen:sine?f=1&f=2").is_err());
        assert!(Uri::parse("nocolon").is_err());
    }

    #[test]
    fn rate_limits() {
        assert!(check_rate(0.0).is_err());
        assert!(check_rate(f64::NAN).is_err());
        assert!(matches!(check_rate(1e9), Err(SourceError::Limit { .. })));
    }

    #[test]
    fn percent_decoding() {
        let mut u = Uri::parse("audio:My%20Mic?x=a+b").unwrap();
        assert_eq!(u.target, "My Mic");
        assert_eq!(u.str("x").unwrap(), "a b");
    }
}
