//! Live capture via cpal (feature `audio`): `audio:default` or `audio:<device name>`.
//!
//! cpal streams are not `Send` on every platform, so a dedicated thread owns the stream. The
//! audio callback only pushes into a lock-free SPSC ring (rtrb); it never blocks or allocates.
//! Samples that do not fit are dropped and counted ([`AudioSource::overflowed`]).
//!
//! Opening, enumerating and closing devices is serialized process-wide ([`backend_lock`]): on
//! Linux, ALSA's PipeWire plugin deadlocks when several threads open and close PCMs at once
//! (`snd_pcm_close` joins a PipeWire loop thread that never exits). The audio callback never
//! takes the lock.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use rtrb::{Consumer, Producer, RingBuffer};
use sa_core::{Block, Samples, Source, SourceError, SourceInfo, SourceKind};

use crate::{MAX_BLOCK_SAMPLES, t0_ns, uri::Uri};

/// How long `read` waits for the first frame before reporting `Timeout`.
const READ_WAIT: Duration = Duration::from_secs(1);

static BACKEND: Mutex<()> = Mutex::new(());

/// Held while any cpal device or stream is opened, enumerated or dropped (see the module docs).
/// Hold it until every `cpal::Device`/`cpal::Stream` created under it has been dropped.
fn backend_lock() -> MutexGuard<'static, ()> {
    // The guarded data is `()`, so a panic while holding it leaves nothing inconsistent.
    BACKEND.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct AudioSource {
    cons: Consumer<f32>,
    overflow: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    info: SourceInfo,
    seq: u64,
    pos: u64,
}

fn find_device(name: &str) -> Result<cpal::Device, SourceError> {
    let host = cpal::default_host();
    if name.is_empty() || name == "default" {
        return host
            .default_input_device()
            .ok_or_else(|| SourceError::Unsupported("no default audio input device".into()));
    }
    host.input_devices()
        .map_err(|e| SourceError::Unsupported(format!("audio devices: {e}")))?
        .find(|d| d.name().is_ok_and(|n| n == name))
        .ok_or_else(|| SourceError::Unsupported(format!("audio device {name:?} not found")))
}

fn build<T>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mut prod: Producer<f32>,
    overflow: Arc<AtomicU64>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    dev.build_input_stream(
        cfg,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let n = prod.slots().min(data.len());
            if let Ok(chunk) = prod.write_chunk_uninit(n) {
                chunk.fill_from_iter(data[..n].iter().map(|&s| s.to_sample::<f32>()));
            }
            if n < data.len() {
                overflow.fetch_add((data.len() - n) as u64, Ordering::Relaxed);
            }
        },
        |_err| {},
        None,
    )
}

impl AudioSource {
    pub fn from_uri(u: &mut Uri) -> Result<Self, SourceError> {
        u.finish()?;
        let name = u.target.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let overflow = Arc::new(AtomicU64::new(0));
        let (stop2, ov2) = (stop.clone(), overflow.clone());
        let thread = std::thread::spawn(move || {
            // The closure's locals (the device, a half-built stream on error) drop before the guard.
            let guard = backend_lock();
            let setup = (|| -> Result<(cpal::Stream, Consumer<f32>, SourceInfo), SourceError> {
                let dev = find_device(&name)?;
                let sup = dev
                    .default_input_config()
                    .map_err(|e| SourceError::Unsupported(format!("audio config: {e}")))?;
                let fmt = sup.sample_format();
                let cfg: cpal::StreamConfig = sup.into();
                let fs = crate::uri::check_rate(cfg.sample_rate.0 as f64)?;
                // ~0.5 s of audio.
                let cap = (fs as usize * cfg.channels as usize / 2).clamp(4096, 1 << 22);
                let (prod, cons) = RingBuffer::<f32>::new(cap);
                let stream = match fmt {
                    cpal::SampleFormat::F32 => build::<f32>(&dev, &cfg, prod, ov2),
                    cpal::SampleFormat::I16 => build::<i16>(&dev, &cfg, prod, ov2),
                    cpal::SampleFormat::U16 => build::<u16>(&dev, &cfg, prod, ov2),
                    cpal::SampleFormat::I32 => build::<i32>(&dev, &cfg, prod, ov2),
                    other => {
                        return Err(SourceError::Unsupported(format!(
                            "audio sample format {other:?}"
                        )));
                    }
                }
                .map_err(|e| SourceError::Unsupported(format!("audio stream: {e}")))?;
                stream
                    .play()
                    .map_err(|e| SourceError::Unsupported(format!("audio play: {e}")))?;
                let info = SourceInfo {
                    id: format!("audio:{}", dev.name().unwrap_or_else(|_| name.clone())),
                    kind: SourceKind::Audio,
                    sample_rate: fs,
                    center_hz: 0.0,
                    channels: cfg.channels,
                    complex: false,
                    seekable: false,
                    duration_s: None,
                };
                Ok((stream, cons, info))
            })();
            drop(guard);
            match setup {
                Ok((stream, cons, info)) => {
                    if tx.send(Ok((cons, info))).is_err() {
                        return;
                    }
                    while !stop2.load(Ordering::Relaxed) {
                        std::thread::park_timeout(Duration::from_millis(200));
                    }
                    let _guard = backend_lock();
                    drop(stream);
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            }
        });
        let (cons, info) = rx
            .recv()
            .map_err(|_| SourceError::Unsupported("audio thread exited".into()))??;
        Ok(Self {
            cons,
            overflow,
            stop,
            thread: Some(thread),
            info,
            seq: 0,
            pos: 0,
        })
    }

    /// Samples dropped because the ring was full.
    pub fn overflowed(&self) -> u64 {
        self.overflow.load(Ordering::Relaxed)
    }
}

impl Source for AudioSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        let ch = self.info.channels.max(1) as usize;
        let start = Instant::now();
        while self.cons.slots() < ch {
            if start.elapsed() > READ_WAIT {
                return Err(SourceError::Timeout);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let frames = (self.cons.slots() / ch).min(max_samples.clamp(1, MAX_BLOCK_SAMPLES));
        let chunk = self
            .cons
            .read_chunk(frames * ch)
            .map_err(|_| SourceError::Malformed("audio ring underrun".into()))?;
        let (a, b) = chunk.as_slices();
        let mut data = Vec::with_capacity(frames * ch);
        data.extend_from_slice(a);
        data.extend_from_slice(b);
        chunk.commit_all();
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

impl Drop for AudioSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/// Input devices on the default host (empty if none or the host is unavailable).
pub fn list_devices() -> Vec<SourceInfo> {
    // Declared first, so it is released after the host and every enumerated device drop.
    let _guard = backend_lock();
    let host = cpal::default_host();
    let Ok(devs) = host.input_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| {
        let name = d.name().ok()?;
        let cfg = d.default_input_config().ok()?;
        Some(SourceInfo {
            id: format!("audio:{name}"),
            kind: SourceKind::Audio,
            sample_rate: cfg.sample_rate().0 as f64,
            center_hz: 0.0,
            channels: cfg.channels(),
            complex: false,
            seekable: false,
            duration_s: None,
        })
    })
    .collect()
}
