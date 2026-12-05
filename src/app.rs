//! Laravel application: management API (port MANAGEMENT_PORT), migrations and console commands.

use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;

laravel::db::migrations!(fn migrations = "database/migrations");

fn api(route: &mut Router) {
    route.get("/health", async || "ok");
}

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_config(|config, env| {
            if let Some(p) = env.get::<u16>("MANAGEMENT_PORT") {
                config.server.port = p;
            }
            if let Some(h) = env.get::<String>("BIND_HOST") {
                config.server.host = h;
            }
        })
        .with_routing(|routing, _| {
            routing.api(api).api_prefix("/api/v1");
        })
}
