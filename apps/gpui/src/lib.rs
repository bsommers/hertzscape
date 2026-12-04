//! Hertzscape GPUI app: native desktop front-end on Zed's GPUI.
//!
//! Data path (`data`) → view models (`model`, `heatmap`) → GPUI views (`ui`). 3D panels are
//! rendered offscreen by sa-render on worker threads (`mesh`) and shown as GPUI images.

pub mod axis;
pub mod cli;
pub mod data;
pub mod export;
pub mod gfx;
pub mod headless;
pub mod heatmap;
pub mod keymap;
pub mod mesh;
pub mod model;
pub mod ring;
pub mod ui;

/// Product name, used for the window title, logs and exports.
pub const APP_NAME: &str = "Hertzscape";
