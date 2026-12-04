mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;

fn new_with(f: impl FnOnce(&mut AnalyzerConfig)) -> Result<Analyzer, ConfigError> {
    let mut c = AnalyzerConfig::default();
    f(&mut c);
    Analyzer::new(c, &info_real(48_000.0, 1))
}

#[test]
fn d03_fft_size_bounds() {
    assert!(new_with(|c| c.fft_size = 64).is_ok());
    assert!(new_with(|c| c.fft_size = 65536).is_ok());
    for bad in [63, 0, 65537, 1000] {
        assert_eq!(
            new_with(|c| c.fft_size = bad).err(),
            Some(ConfigError::FftSize(bad))
        );
    }
}

#[test]
fn d04_overlap_bounds() {
    assert!(new_with(|c| c.overlap = 0.0).is_ok());
    assert!(new_with(|c| c.overlap = 0.95).is_ok());
    assert!(matches!(
        new_with(|c| c.overlap = 0.96).err(),
        Some(ConfigError::Overlap(_))
    ));
    assert!(matches!(
        new_with(|c| c.overlap = f32::NAN).err(),
        Some(ConfigError::Overlap(_))
    ));
}
