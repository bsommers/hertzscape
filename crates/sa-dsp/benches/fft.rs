use criterion::{Criterion, black_box, criterion_group, criterion_main};
use sa_core::*;
use sa_dsp::Analyzer;

fn bench(c: &mut Criterion) {
    for n in [4096u32, 65536] {
        let cfg = AnalyzerConfig {
            fft_size: n,
            overlap: 0.0,
            output_rate_hz: 240.0,
            peaks: 8,
            ..AnalyzerConfig::default()
        };
        let info = SourceInfo {
            id: "bench".into(),
            kind: SourceKind::Generator,
            sample_rate: 48_000.0,
            center_hz: 0.0,
            channels: 1,
            complex: false,
            seekable: false,
            duration_s: None,
        };
        let mut a = Analyzer::new(cfg, &info).unwrap();
        let data: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut seq = 0u64;
        c.bench_function(&format!("push_fft_{n}"), |b| {
            b.iter(|| {
                let block = Block {
                    seq,
                    // advance source time by 1 s per push so every push emits
                    t0_ns: seq * 1_000_000_000,
                    sample_rate: 48_000.0,
                    center_hz: 0.0,
                    samples: Samples::Real {
                        channels: 1,
                        data: data.clone(),
                    },
                };
                seq += 1;
                black_box(a.push(&block))
            })
        });
    }
}

/// T14 decimation cost: one 2.4 MS/s complex block of 240k samples (0.1 s) through the zoom
/// front end (NCO + FIR chain) and the FFT. Throughput is reported in input samples/s, so
/// real time needs > 2.4 Melem/s. Spans: 10 kHz (/240 = 2·2·60) and 1 kHz (/2400 = 2^6·37.5
/// → 2^6·37 = 2368) and 200 kHz (/12, single stage).
fn bench_zoom(c: &mut Criterion) {
    const FS: f64 = 2.4e6;
    const LEN: usize = 240_000;
    let info = SourceInfo {
        id: "bench".into(),
        kind: SourceKind::Generator,
        sample_rate: FS,
        center_hz: 100e6,
        channels: 1,
        complex: true,
        seekable: false,
        duration_s: None,
    };
    let data: Vec<Complex32> = (0..LEN)
        .map(|i| Complex32::from_polar(0.5, i as f32 * 0.001))
        .collect();
    let mut g = c.benchmark_group("zoom");
    g.throughput(criterion::Throughput::Elements(LEN as u64));
    for span in [200e3, 10e3, 1e3] {
        let cfg = AnalyzerConfig {
            fft_size: 4096,
            overlap: 0.0,
            output_rate_hz: 240.0,
            zoom: Some(Zoom {
                center_hz: 100.1e6,
                span_hz: span,
            }),
            ..AnalyzerConfig::default()
        };
        let mut a = Analyzer::new(cfg, &info).unwrap();
        let mut seq = 0u64;
        g.bench_function(format!("span_{span}"), |b| {
            b.iter(|| {
                let block = Block {
                    seq,
                    t0_ns: seq * 100_000_000,
                    sample_rate: FS,
                    center_hz: 100e6,
                    samples: Samples::Complex(data.clone()),
                };
                seq += 1;
                black_box(a.push(&block))
            })
        });
    }
    g.finish();
}

criterion_group!(benches, bench, bench_zoom);
criterion_main!(benches);
