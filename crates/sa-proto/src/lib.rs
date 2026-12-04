//! sa-proto: the `GLF1` binary frame codec and the control-channel JSON messages.
//!
//! Authoritative layout: `specs/001-neon-spectrum/contracts/wire-frame.md`.
//! Generated artifacts: `contracts/control.schema.json` (bin `gen-schema`) and
//! `tests/fixtures/frames/*.glf` + `*.json` (bin `gen-fixtures`); both are drift-checked by
//! `scripts/check_generated.sh` and by the `p04_*` tests.

mod control;
pub mod fixtures;
mod frame;

pub use control::{
    ClientKind, ClientMsg, ControlError, RecordAction, RecordFormat, RecordingInfo, ServerMsg,
    StreamState, control_schema_json, parse_client,
};
pub use frame::{
    DecodeError, Decoded, EncodeError, FLAG_COMPLEX, FLAG_FFTSHIFTED, FLAG_TLVS, HEADER_LEN, MAGIC,
    MAX_STATS_JSON, TLV_BAND_EDGES, TLV_OVERLOAD, TLV_PEAK_HZ_F64, TLV_STATS, VER_MAJOR, VER_MINOR,
    decode, decode_ext, encode, encode_with_stats, try_encode,
};
