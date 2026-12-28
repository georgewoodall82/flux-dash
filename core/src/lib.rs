//! Flux, a dashboard for the Xbox 360: everything but the console itself.

pub mod anim;
pub mod archive;
pub mod app;
pub mod art;
pub mod assets;
pub mod avatar;
pub mod canvas;
pub mod case_art;
pub mod card_art;
pub mod config;
pub mod covers;
pub mod details;
pub mod keyboard;
pub mod page;
pub mod parallel;
pub mod picker;
pub mod pieces;
pub mod store;
pub mod updates;
pub mod disc;
pub mod drive;
pub mod files;
pub mod formats;
pub mod ftp;
pub mod homebrew;
pub mod http;
pub mod idle;
pub mod input;
pub mod iso;
pub mod library;
pub mod platform;
pub mod sound;
pub mod theme;
pub mod xenos;

pub use app::{App, Redraw};
