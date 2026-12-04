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

criterion_group!(benches, bench);
criterion_main!(benches);
