//! Core logic for RoxTheRipper.
//!
//! This crate has no user interface and no Tauri dependency, so the desktop app
//! and the `rox-cli` tool share one implementation.

pub mod classify;
pub mod fsutil;
pub mod identify;
pub mod jobs;
pub mod legal;
pub mod library;
pub mod makemkv;
pub mod media;
pub mod organise;
pub mod outbound;
pub mod platform;
pub mod settings;
pub mod source;
