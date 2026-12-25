//! Flux, a dashboard for the Xbox 360: everything but the console itself.

pub mod anim;
pub mod app;
pub mod art;
pub mod assets;
pub mod avatar;
pub mod canvas;
pub mod card_art;
pub mod config;
pub mod files;
pub mod formats;
pub mod input;
pub mod library;
pub mod platform;
pub mod theme;
pub mod xenos;

pub use app::{App, Redraw};
