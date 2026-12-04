mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;
use std::f64::consts::PI;

#[test]
fn d06_complex_tone_fftshifted() {
    let fs = 2.4e6;
    let center = 100e6;
    let n = 4096usize;
    let x: Vec<Complex32> = (0..n)
        .map(|i| {
            let ph = 2.0 * PI * 100e3 * i as f64 / fs;
            Complex32::new(ph.cos() as f32, ph.sin() as f32)
        })
        .collect();
    let mut cfg = plain(n as u32, Window::Hann);
    cfg.emit_iq = true;
    cfg.emit_time = false;
    let mut a = Analyzer::new(cfg, &info_complex(fs, center)).unwrap();
    let out = a.push(&Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: fs,
        center_hz: center,
        samples: Samples::Complex(x),
    });
    let f = of_kind(&out, FrameKind::PowerDb)[0];
    assert_eq!(f.data.len(), n);
    assert!(f.complex_source && f.fftshifted);
    assert_eq!(f.stream_id, 0);
    assert!((f.f_start_hz - (center - fs / 2.0)).abs() < 1e-3);
    let pk = argmax(&f.data);
    let hz = f.f_start_hz + pk as f64 * f.f_step_hz;
    assert!((hz - 100.1e6).abs() <= f.f_step_hz, "{hz}");
    assert!(f.data[pk] > -1.5 && f.data[pk] < 0.5, "{}", f.data[pk]);
    let iq = of_kind(&out, FrameKind::IqPoints);
    assert_eq!(iq.len(), 1);
    assert!(iq[0].data.len() <= 4096 && iq[0].data.len().is_multiple_of(2));
}
