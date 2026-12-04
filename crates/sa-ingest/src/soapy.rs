//! SoapySDR hardware (feature `sdr`): `soapy:driver=rtlsdr?fc=&fs=&gain=`.
//! Requires libSoapySDR at build time; the default build does not compile this module.

use num_complex::Complex;
use sa_core::{Block, Samples, Source, SourceError, SourceInfo, SourceKind};
use soapysdr::{Device, Direction, ErrorCode, RxStream};

use crate::{MAX_BLOCK_SAMPLES, t0_ns, uri::Uri};

const READ_TIMEOUT_US: i64 = 1_000_000;

pub struct SoapySource {
    _dev: Device,
    stream: RxStream<Complex<f32>>,
    info: SourceInfo,
    seq: u64,
    pos: u64,
}

fn soapy_err(e: soapysdr::Error) -> SourceError {
    match e.code {
        ErrorCode::Timeout => SourceError::Timeout,
        _ => SourceError::Unsupported(format!("soapysdr: {e}")),
    }
}

impl SoapySource {
    pub fn from_uri(u: &mut Uri) -> Result<Self, SourceError> {
        let fc = u.f64("fc")?.unwrap_or(100e6);
        let fs = u.sample_rate("fs", Some(2.048e6))?;
        let gain = u.f64("gain")?;
        u.finish()?;
        let dev = Device::new(u.target.as_str()).map_err(soapy_err)?;
        dev.set_sample_rate(Direction::Rx, 0, fs)
            .map_err(soapy_err)?;
        dev.set_frequency(Direction::Rx, 0, fc, ())
            .map_err(soapy_err)?;
        match gain {
            Some(g) => {
                dev.set_gain_mode(Direction::Rx, 0, false)
                    .map_err(soapy_err)?;
                dev.set_gain(Direction::Rx, 0, g).map_err(soapy_err)?;
            }
            None => dev
                .set_gain_mode(Direction::Rx, 0, true)
                .map_err(soapy_err)?,
        }
        let mut stream = dev.rx_stream::<Complex<f32>>(&[0]).map_err(soapy_err)?;
        stream.activate(None).map_err(soapy_err)?;
        Ok(Self {
            _dev: dev,
            stream,
            info: SourceInfo {
                id: format!("soapy:{}", u.target),
                kind: SourceKind::Soapy,
                sample_rate: fs,
                center_hz: fc,
                channels: 1,
                complex: true,
                seekable: false,
                duration_s: None,
            },
            seq: 0,
            pos: 0,
        })
    }
}

impl Source for SoapySource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        let n = max_samples
            .clamp(1, MAX_BLOCK_SAMPLES)
            .min(self.stream.mtu().unwrap_or(65_536));
        let mut buf = vec![Complex::new(0.0f32, 0.0); n];
        let got = self
            .stream
            .read(&mut [&mut buf[..]], READ_TIMEOUT_US)
            .map_err(soapy_err)?;
        buf.truncate(got);
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(self.pos, self.info.sample_rate),
            sample_rate: self.info.sample_rate,
            center_hz: self.info.center_hz,
            samples: Samples::Complex(buf),
        };
        self.seq += 1;
        self.pos += got as u64;
        Ok(Some(block))
    }
}
