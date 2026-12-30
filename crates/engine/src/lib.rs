//! Records an area of the screen with the GPU's H.264 encoder and makes small copies to share.

mod aac;
pub mod audio;
mod capture;
mod clock;
mod edit;
mod error;
mod export;
mod gpu;
pub mod mp4;
mod read;
mod recorder;
mod stretch;

pub use capture::Area;
pub use edit::Edit;
pub use error::{Error, Result};
pub use export::{Progress, Quality, export};
pub use read::peaks;
pub use recorder::{FPS, Finished, Options, Recorder};
