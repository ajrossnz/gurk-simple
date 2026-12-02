//! Signal Messenger client for terminal

pub mod app;
pub mod backoff;
mod channels;
mod chime;
pub mod command;
pub mod config;
pub mod cursor;
pub mod data;
#[cfg(feature = "dev")]
pub mod dev;
pub(crate) mod emoji;
pub mod event;
pub mod file_browser;
pub mod image_preview;
pub mod input;
pub mod onboarding;
pub mod passphrase;
pub mod reaction_picker;
pub mod receipt;
pub mod shortcuts;
pub mod signal;
pub mod storage;
pub mod ui;
pub mod util;
