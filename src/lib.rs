//! Remnawave Subscription Gateway.

pub mod attempts;
pub mod auth;
pub mod clock;
pub mod config;
pub mod console;
pub mod domain;
pub mod http;
pub mod metrics;
pub mod openapi;
pub mod policy;
pub mod proxy;
pub mod render;
pub mod routes;
pub mod services;
pub mod settings;
pub mod storage;
pub mod subscription;

mod app;
pub use app::configure;
