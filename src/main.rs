//! The `gateway` binary. See docs/adr/0001-runtime-topology.md.
//!
//! - No arguments, or `serve`: one process, one Tokio runtime, two listeners sharing one
//!   `Gateway` — the subscription hot path on `BIND_HOST:SUBSCRIPTION_PORT` (raw Axum) and the
//!   Laravel management application on `BIND_HOST:MANAGEMENT_PORT` — plus the background startup
//!   task. The framework's own `serve` command would only serve the management application, so
//!   `serve` is handled here and both spellings take this single code path.
//! - Anything else: a framework console command (`migrate`, `token:*`, `list`, ...).

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;

use app::services::gateway::{Gateway, LoadedConfig};
use app::services::startup::Startup;
use laravel::foundation::LoggingError;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => serve(),
        [first] if first == "serve" => serve(),
        [first, ..] if first == "serve" => {
            eprintln!(
                "`gateway serve` takes no options: set BIND_HOST, SUBSCRIPTION_PORT and MANAGEMENT_PORT instead"
            );
            ExitCode::from(2)
        }
        _ => app::configure().run(),
    }
}

fn serve() -> ExitCode {
    let app = match app::configure().try_create() {
        Ok(app) => app,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    // /docs/api (OPENAPI_UI_ENABLED=true only) documents the route table; handlers cannot read it.
    laravel_openapi::remember_routes(&app);
    let config = match app.config().get::<LoadedConfig>().cloned() {
        Some(LoadedConfig(Ok(config))) => config,
        Some(LoadedConfig(Err(errors))) => {
            eprintln!("invalid configuration, the gateway did not start:");
            for e in &errors.0 {
                eprintln!("  {e}");
            }
            return ExitCode::FAILURE;
        }
        None => {
            eprintln!("gateway configuration missing");
            return ExitCode::FAILURE;
        }
    };
    let _logs = match app.init_logging() {
        Ok(guard) => Some(guard),
        Err(LoggingError::AlreadyInstalled) => None,
        Err(e) => {
            eprintln!("cannot install logging: {e}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("failed to start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        if let Err(e) = app.boot().await {
            eprintln!("the application failed to boot: {e:#}");
            return ExitCode::FAILURE;
        }
        let gateway: Arc<Gateway> = app.resolve::<Gateway>().await.into();

        let address = (config.bind_host.clone(), config.subscription_port);
        let listener = match tokio::net::TcpListener::bind(address.clone()).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "cannot bind the subscription listener on {}:{}: {e}",
                    address.0, address.1
                );
                return ExitCode::FAILURE;
            }
        };
        tracing::info!(
            host = %address.0,
            port = address.1,
            "subscription listener started"
        );

        // One stop signal for both listeners: SIGTERM/Ctrl+C, or the management server ending.
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let signal_stop = stop.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            let _ = signal_stop.send(true);
        });
        let grace = *app.config().server.shutdown_timeout;
        let mut stopped_rx = stopped.clone();
        let subscription = tokio::spawn(app::subscription::serve(
            listener,
            app::subscription::router(Arc::clone(&gateway)),
            async move {
                let _ = stopped_rx.wait_for(|s| *s).await;
            },
            grace,
        ));
        gateway
            .readiness
            .subscription_listening
            .store(true, std::sync::atomic::Ordering::Release);

        let startup = tokio::spawn(Startup::for_gateway(Arc::clone(&gateway), app.clone()).run());

        let journal = gateway.pg.clone().map(|pg| {
            let journal = Arc::clone(&gateway.attempts);
            tokio::spawn(async move { journal.run(Arc::new(pg)).await })
        });

        // The validated gateway configuration is authoritative (MANAGEMENT_PORT defaults to 3021;
        // the framework's own `server.port` default would be 8000 when the variable is unset).
        let management = (config.bind_host.clone(), config.management_port);
        let served = app.serve(management).await;
        let _ = stop.send(true);
        startup.abort();
        if let Some(journal) = journal {
            journal.abort();
        }
        gateway
            .readiness
            .subscription_listening
            .store(false, std::sync::atomic::Ordering::Release);

        let mut code = ExitCode::SUCCESS;
        if let Err(e) = served {
            eprintln!("management listener failed: {e}");
            code = ExitCode::FAILURE;
        }
        match subscription.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                eprintln!("subscription listener failed: {e}");
                code = ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("subscription listener task failed: {e}");
                code = ExitCode::FAILURE;
            }
        }
        code
    })
}

/// Ctrl+C or SIGTERM. The framework listens for the same signals for the management listener;
/// its own listener is not public, so the subscription listener registers its own.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
}
