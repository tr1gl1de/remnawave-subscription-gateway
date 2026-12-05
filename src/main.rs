use std::process::ExitCode;

fn main() -> ExitCode {
    let serve = std::env::args_os().len() == 1;
    if !serve {
        return app::configure().run();
    }
    let app = match app::configure().try_create() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let _logs = app.init_logging().ok();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let l = tokio::net::TcpListener::bind("127.0.0.1:3020")
            .await
            .unwrap();
        tokio::spawn(async move {
            let r = laravel::axum::Router::new().fallback(async || "sub-ok");
            laravel::axum::serve(l, r).await.ok();
        });
        let addr = (app.config().server.host.clone(), app.config().server.port);
        app.serve(addr)
            .await
            .map(|_| ExitCode::SUCCESS)
            .unwrap_or(ExitCode::FAILURE)
    })
}
