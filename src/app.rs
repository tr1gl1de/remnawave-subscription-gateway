use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;

fn api(route: &mut Router) {
    route.get("/health", async || "mgmt-ok");
}

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_config(|config, env| {
            if let Some(p) = env.get::<u16>("MANAGEMENT_PORT") {
                config.server.port = p;
            }
        })
        .with_routing(|routing, _| {
            routing.api(api).api_prefix("/api/v1");
        })
}
