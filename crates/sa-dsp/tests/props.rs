mod common;
use common::*;
use proptest::prelude::*;
use sa_core::*;
use sa_dsp::Analyzer;

fn cfg(n: u32) -> AnalyzerConfig {
    let mut c = plain(n, Window::Rect);
    c.db_floor = -300.0;
    c
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn d05_parseval_complex(exp in 6u32..=12, seed in proptest::collection::vec(-1.0f32..1.0, 2 * 4096)) {
        let n = 1usize << exp;
        let x: Vec<Complex32> = (0..n).map(|i| Complex32::new(seed[2 * i], seed[2 * i + 1])).collect();
        let mean_power: f64 = x.iter().map(|z| z.norm_sqr() as f64).sum::<f64>() / n as f64;
        let mut a = Analyzer::new(cfg(n as u32), &info_complex(1e6, 0.0)).unwrap();
        let out = a.push(&Block { seq: 0, t0_ns: 0, sample_rate: 1e6, center_hz: 0.0, samples: Samples::Complex(x) });
        let f = of_kind(&out, FrameKind::PowerDb)[0];
        // Rect window, |X|^2/N^2 per bin: sum == mean square of x.
        let s: f64 = f.data.iter().map(|d| lin(*d)).sum();
        prop_assert!(((s - mean_power) / mean_power).abs() < 1e-4, "{} vs {}", s, mean_power);
    }

    #[test]
    fn d05_parseval_real(exp in 6u32..=12, seed in proptest::collection::vec(-1.0f32..1.0, 4096)) {
        let n = 1usize << exp;
        let x = seed[..n].to_vec();
        let mean_power: f64 = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / n as f64;
        let mut a = Analyzer::new(cfg(n as u32), &info_real(48_000.0, 1)).unwrap();
        let out = a.push(&real_block(0, 0, 48_000.0, 1, x));
        let f = of_kind(&out, FrameKind::PowerDb)[0];
        // One-sided bins are scaled so a sine peak reads its amplitude^2; interior bins carry 2x mean-square.
        let last = f.data.len() - 1;
        let s: f64 = f.data.iter().enumerate()
            .map(|(i, d)| if i == 0 || i == last { lin(*d) } else { lin(*d) / 2.0 })
            .sum();
        prop_assert!(((s - mean_power) / mean_power).abs() < 1e-4, "{} vs {}", s, mean_power);
    }

    #[test]
    fn push_never_panics_on_arbitrary_input(
        data in proptest::collection::vec(proptest::num::f32::ANY, 0..3000),
        ch in 0u16..4,
        fs in proptest::num::f64::ANY,
    ) {
        let c = AnalyzerConfig {
            fft_size: 256,
            emit_time: true,
            bands: Some(BandSpec::ThirdOctave),
            ..AnalyzerConfig::default()
        };
        let mut a = Analyzer::new(c, &info_real(48_000.0, 2)).unwrap();
        let out = a.push(&real_block(0, 0, 48_000.0, ch, data.clone()));
        let mut b = real_block(1, 0, 48_000.0, ch, data);
        b.sample_rate = fs;
        let out2 = a.push(&b);
        for f in out.iter().chain(out2.iter()) {
            prop_assert!(f.data.iter().all(|x| x.is_finite()));
        }
    }
}
