//! `s` snapshot (PNG waterfall + JSON + CSV of the current spectrum) and `r` recording
//! (received frames as a GLF1 stream: u32 LE length + GLF1 message, repeated).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use sa_core::SpectrumFrame;

use crate::heatmap::{Palette, build_waterfall_bgra};
use crate::model::Model;

pub fn stamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Write `<dir>/hertzscape-<stamp>.{png,json,csv}`; returns the base path.
pub fn snapshot(
    dir: &Path,
    m: &Model,
    pal: &Palette,
    range: (f32, f32),
) -> Result<PathBuf, String> {
    let base = dir.join(format!("hertzscape-{}", stamp()));
    let t = &m.trace;
    let json = serde_json::json!({
        "app": crate::APP_NAME,
        "source": m.info.as_ref().map(|i| i.id.clone()),
        "f_start_hz": t.f_start,
        "f_step_hz": t.f_step,
        "power_db": t.db,
        "peak_hold_db": t.peak,
        "peaks": m.peaks.iter().map(|(hz, db)| serde_json::json!({"hz": hz, "db": db})).collect::<Vec<_>>(),
        "frames": m.stats.frames,
        "seq_gaps": m.stats.seq_gaps,
    });
    std::fs::write(base.with_extension("json"), json.to_string()).map_err(|e| e.to_string())?;
    let mut csv = String::from("hz,db,peak_db\n");
    for (i, (d, p)) in t.db.iter().zip(&t.peak).enumerate() {
        csv.push_str(&format!("{},{d},{p}\n", t.freq_at(i as f32)));
    }
    std::fs::write(base.with_extension("csv"), csv).map_err(|e| e.to_string())?;
    let w = m.waterfall_w.max(1);
    let h = m.waterfall.capacity();
    let mut px = build_waterfall_bgra(&m.waterfall, w, h, pal, range);
    crate::heatmap::rgba_to_bgra(&mut px); // back to RGBA
    image::save_buffer(
        base.with_extension("png"),
        &px,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| e.to_string())?;
    Ok(base)
}

pub struct Recorder {
    out: BufWriter<File>,
    pub path: PathBuf,
    pub frames: u64,
}

impl Recorder {
    pub fn create(dir: &Path) -> Result<Self, String> {
        let path = dir.join(format!("hertzscape-{}.glfs", stamp()));
        let f = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            out: BufWriter::new(f),
            path,
            frames: 0,
        })
    }

    pub fn write(&mut self, f: &SpectrumFrame) -> std::io::Result<()> {
        let Ok(b) = sa_proto::try_encode(f) else {
            return Ok(());
        };
        self.out.write_all(&(b.len() as u32).to_le_bytes())?;
        self.out.write_all(&b)?;
        self.frames += 1;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<PathBuf> {
        self.out.flush()?;
        Ok(self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_core::FrameKind;
    use std::time::Instant;

    fn dir() -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("hz-gpui-test-{}-{}", std::process::id(), stamp()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn frame(seq: u64) -> SpectrumFrame {
        SpectrumFrame {
            seq,
            t_ns: 0,
            stream_id: 0,
            kind: FrameKind::PowerDb,
            f_start_hz: 0.0,
            f_step_hz: 10.0,
            data: vec![-80.0, -10.0, -70.0],
            complex_source: false,
            fftshifted: false,
            band_edges_hz: None,
            overload: false,
        }
    }

    #[test]
    fn g01_snapshot_and_record_roundtrip() {
        let d = dir();
        let mut m = Model::new();
        m.ingest(frame(0), Instant::now());
        let base = snapshot(&d, &m, &crate::heatmap::palette("tron-ice"), (-100.0, 0.0)).unwrap();
        let csv = std::fs::read_to_string(base.with_extension("csv")).unwrap();
        assert_eq!(csv.lines().count(), 4);
        assert!(csv.contains("10,-10,-10"));
        let js: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(base.with_extension("json")).unwrap())
                .unwrap();
        assert_eq!(js["power_db"].as_array().unwrap().len(), 3);
        let png = std::fs::read(base.with_extension("png")).unwrap();
        assert_eq!(&png[1..4], b"PNG");

        let mut r = Recorder::create(&d).unwrap();
        r.write(&frame(1)).unwrap();
        r.write(&frame(2)).unwrap();
        let p = r.finish().unwrap();
        let bytes = std::fs::read(p).unwrap();
        let n = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let f = sa_proto::decode(&bytes[4..4 + n]).unwrap();
        assert_eq!(f.seq, 1);
        let f2 = sa_proto::decode(&bytes[8 + n..]).unwrap();
        assert_eq!(f2.seq, 2);
        std::fs::remove_dir_all(d).ok();
    }
}
