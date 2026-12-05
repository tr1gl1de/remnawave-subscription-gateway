//! Remnawave Subscription Gateway.

pub mod auth;
pub mod clock;
pub mod config;
pub mod domain;
pub mod metrics;
pub mod policy;
pub mod render;
pub mod settings;

mod app;
pub use app::configure;
