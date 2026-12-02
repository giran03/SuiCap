//! Work done by the bundled `ffmpeg.exe`: exact (re-encoding) export, encoder detection
//! and the waveform. Everything here starts the program through `edit::tools`.

pub mod args;
pub mod encoders;
pub mod runner;
pub mod waveform;
