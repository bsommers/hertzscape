mod common;

use common::{complex_data, drain, real_data, tempdir};
use sa_ingest::{SourceError, open_source, sigmf};

fn write_pair(dir: &std::path::Path, stem: &str, meta: &str, data: &[u8]) -> std::path::PathBuf {
    let m = dir.join(format!("{stem}.sigmf-meta"));
    std::fs::write(&m, meta).unwrap();
    std::fs::write(dir.join(format!("{stem}.sigmf-data")), data).unwrap();
    m
}

fn meta(dt: &str, fs: f64, fc: f64) -> String {
    format!(
        r#"{{"global":{{"core:datatype":"{dt}","core:sample_rate":{fs},"core:version":"1.0.0"}},
            "captures":[{{"core:sample_start":0,"core:frequency":{fc}}}],"annotations":[]}}"#
    )
}

#[test]
fn i08_sigmf_cf32_info_and_samples() {
    let dir = tempdir();
    let mut data = Vec::new();
    for i in 0..100 {
        data.extend((i as f32 / 100.0).to_le_bytes());
        data.extend((-(i as f32) / 100.0).to_le_bytes());
    }
    let m = write_pair(dir.path(), "rec", &meta("cf32_le", 2.4e6, 433.92e6), &data);
    let mut s = open_source(&format!("sigmf:{}", m.display())).unwrap();
    let info = s.info().clone();
    assert_eq!(info.sample_rate, 2.4e6);
    assert_eq!(info.center_hz, 433.92e6);
    assert!(info.complex && info.seekable);
    assert!((info.duration_s.unwrap() - 100.0 / 2.4e6).abs() < 1e-12);
    let z = complex_data(&drain(s.as_mut(), 32));
    assert_eq!(z.len(), 100);
    assert_eq!(z[50].re, 0.5);
    assert_eq!(z[50].im, -0.5);
}

#[test]
fn i08_sigmf_other_datatypes() {
    let dir = tempdir();
    let m = write_pair(
        dir.path(),
        "a",
        &meta("ci16_le", 1e6, 1e9),
        &[0, 0x40, 0, 0xC0],
    );
    let z = complex_data(&drain(
        open_source(&format!("sigmf:{}", m.display()))
            .unwrap()
            .as_mut(),
        8,
    ));
    assert_eq!((z[0].re, z[0].im), (0.5, -0.5));

    let m = write_pair(dir.path(), "b", &meta("cu8", 1e6, 0.0), &[255, 0]);
    let z = complex_data(&drain(
        open_source(&format!("sigmf:{}", m.display()))
            .unwrap()
            .as_mut(),
        8,
    ));
    assert_eq!((z[0].re, z[0].im), (1.0, -1.0));

    let m = write_pair(dir.path(), "c", &meta("ci8", 1e6, 0.0), &[64, 192]);
    let z = complex_data(&drain(
        open_source(&format!("sigmf:{}", m.display()))
            .unwrap()
            .as_mut(),
        8,
    ));
    assert_eq!((z[0].re, z[0].im), (0.5, -0.5));

    let m = write_pair(
        dir.path(),
        "d",
        &meta("rf32_le", 48e3, 0.0),
        &0.25f32.to_le_bytes(),
    );
    let mut s = open_source(&format!("sigmf:{}", m.display())).unwrap();
    assert!(!s.info().complex);
    assert_eq!(real_data(&drain(s.as_mut(), 8)).1, vec![0.25]);
}

#[test]
fn i09_sigmf_meta_over_1mib() {
    let dir = tempdir();
    let mut big = meta("cf32_le", 1e6, 0.0);
    big.push_str(&" ".repeat(sa_core::limits::MAX_SIGMF_META));
    let m = write_pair(dir.path(), "big", &big, &[]);
    assert!(matches!(
        open_source(&format!("sigmf:{}", m.display())),
        Err(SourceError::Limit {
            what: "sigmf meta bytes",
            ..
        })
    ));
}

#[test]
fn i09_sigmf_wrong_datatype() {
    let dir = tempdir();
    for dt in ["cf64_le", "ci16_be", "cf32_be", "nonsense"] {
        let m = write_pair(dir.path(), dt, &meta(dt, 1e6, 0.0), &[0; 16]);
        assert!(
            matches!(
                open_source(&format!("sigmf:{}", m.display())),
                Err(SourceError::Unsupported(_))
            ),
            "{dt}"
        );
    }
}

#[test]
fn i09_sigmf_missing_data_file() {
    let dir = tempdir();
    let m = dir.path().join("lonely.sigmf-meta");
    std::fs::write(&m, meta("cf32_le", 1e6, 0.0)).unwrap();
    match open_source(&format!("sigmf:{}", m.display())) {
        Err(SourceError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        other => panic!("expected Io(NotFound), got {:?}", other.err()),
    }
}

#[test]
fn i09_sigmf_malformed_meta() {
    for (name, bytes) in [
        ("not json", &b"{nope"[..]),
        ("no global", &br#"{"captures":[]}"#[..]),
        ("no datatype", &br#"{"global":{"core:sample_rate":1}}"#[..]),
        ("no rate", &br#"{"global":{"core:datatype":"cu8"}}"#[..]),
        (
            "zero rate",
            &br#"{"global":{"core:datatype":"cu8","core:sample_rate":0}}"#[..],
        ),
    ] {
        assert!(
            matches!(sigmf::parse_meta(bytes), Err(SourceError::Malformed(_))),
            "{name}"
        );
    }
    let dir = tempdir();
    let p = dir.path().join("x.json");
    std::fs::write(&p, meta("cu8", 1.0, 0.0)).unwrap();
    assert!(matches!(
        open_source(&format!("sigmf:{}", p.display())),
        Err(SourceError::Malformed(_))
    ));
}
