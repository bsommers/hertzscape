mod common;

use std::io::Cursor;

use common::{drain, real_data, tempdir};
use sa_ingest::csv::{ColSpec, CsvSource, MAX_LINE};
use sa_ingest::{Source, SourceError, open_source};

fn mem(text: &str, cols: &[ColSpec]) -> Result<CsvSource, SourceError> {
    CsvSource::new(
        Box::new(Cursor::new(text.as_bytes().to_vec())),
        cols,
        100.0,
        "csv:mem".into(),
    )
}

#[test]
fn i04_header_named_column_and_rate() {
    let dir = tempdir();
    let p = dir.path().join("d.csv");
    std::fs::write(
        &p,
        "time,volts,amps\n0,1.5,9\n1,-2.25,9\n\n# comment\n2,3e-1,9\r\n",
    )
    .unwrap();
    let mut s = open_source(&format!("csv:{}?col=volts&fs=1000", p.display())).unwrap();
    assert_eq!(s.info().sample_rate, 1000.0);
    assert_eq!(s.info().channels, 1);
    let (_, d) = real_data(&drain(s.as_mut(), 2));
    assert_eq!(d, vec![1.5, -2.25, 0.3]);
}

#[test]
fn i04_index_columns_no_header_multichannel() {
    let mut s = mem(
        "1;2;3\n4;5;6\n7;8;9\n",
        &[ColSpec::Index(2), ColSpec::Index(0)],
    )
    .unwrap();
    assert_eq!(s.info().channels, 2);
    let (ch, d) = real_data(&drain(&mut s, 10));
    assert_eq!(ch, 2);
    assert_eq!(d, vec![3.0, 1.0, 6.0, 4.0, 9.0, 7.0]);
}

#[test]
fn i04_header_with_index_column_and_tabs() {
    let mut s = mem("a\tb\n0.5\t1\n0.25\t2\n", &[ColSpec::Index(1)]).unwrap();
    let (_, d) = real_data(&drain(&mut s, 10));
    assert_eq!(d, vec![1.0, 2.0]);
}

#[test]
fn i04_empty_file_ends_cleanly() {
    let mut s = mem("", &[ColSpec::Index(0)]).unwrap();
    assert!(s.read(10).unwrap().is_none());
}

#[test]
fn i05_ragged_row_names_line() {
    let mut s = mem("x,y\n1,2\n3\n", &[ColSpec::Index(1)]).unwrap();
    let e = s.read(10).unwrap_err().to_string();
    assert!(e.contains("line 3"), "{e}");
}

#[test]
fn i05_non_numeric_names_line() {
    let mut s = mem("1\n2\nthree\n4\n", &[ColSpec::Index(0)]).unwrap();
    let e = s.read(10).unwrap_err();
    assert!(matches!(e, SourceError::Malformed(_)));
    assert!(e.to_string().contains("line 3"), "{e}");
}

#[test]
fn i05_unknown_column_name() {
    let e = mem("a,b\n1,2\n", &[ColSpec::Name("c".into())])
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("line 1") && e.contains("\"c\""), "{e}");
}

#[test]
fn i05_ten_megabyte_line_rejected_without_oom() {
    let mut text = String::from("1\n2\n");
    text.push_str(&"9".repeat(10 * 1024 * 1024));
    text.push('\n');
    let mut s = mem(&text, &[ColSpec::Index(0)]).unwrap();
    let e = loop {
        match s.read(1) {
            Ok(Some(_)) => continue,
            Ok(None) => panic!("expected an error"),
            Err(e) => break e.to_string(),
        }
    };
    assert!(
        e.contains("line 3") && e.contains(&MAX_LINE.to_string()),
        "{e}"
    );
}

#[test]
fn i05_bad_csv_uris() {
    assert!(matches!(
        open_source("csv:/nonexistent.csv"),
        Err(SourceError::Io(_))
    ));
    assert!(matches!(
        open_source("csv:/x.csv?fs=-1"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("csv:"),
        Err(SourceError::Malformed(_))
    ));
}
