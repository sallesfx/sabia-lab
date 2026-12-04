use std::sync::Arc;

use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tracing_subscriber::EnvFilter;

use sabia_lab::api::{build_router, AppState};
use sabia_lab::config::Config;
use sabia_lab::db::Database;
use sabia_lab::scanner;
use sabia_lab::transcode::TranscodeService;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("sabia_lab=info,tower_http=info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();

    let config = Config::from_env();
    tracing::info!(
        bind_addr = %config.bind_addr,
        courses_dir = %config.courses_dir.display(),
        data_dir = %config.data_dir.display(),
        web_dir = %config.web_dir.display(),
        "Iniciando sabia-lab"
    );

    let db_path = config.db_path();
    let db = tokio::task::spawn_blocking(move || Database::open(&db_path)).await??;

    let courses_dir = config.courses_dir.clone();
    let initial_library =
        tokio::task::spawn_blocking(move || scanner::scan_courses(&courses_dir)).await??;

    if initial_library.courses_dir_exists {
        tracing::info!(
            courses = initial_library.courses.len(),
            lessons = initial_library.lessons_by_id.len(),
            "Escaneamento inicial concluído"
        );
    } else {
        tracing::warn!(
            courses_dir = %config.courses_dir.display(),
            "Diretório de cursos ainda não existe; biblioteca iniciada vazia"
        );
    }

    let cache_dir = config.transcode_cache_dir();
    let max_cache_mb = config.transcode_cache_max_mb;
    let threads = config.transcode_threads;
    let transcode =
        tokio::task::spawn_blocking(move || TranscodeService::detect(cache_dir, max_cache_mb, threads))
            .await?;

    let state = AppState {
        config: config.clone(),
        db,
        library: Arc::new(RwLock::new(initial_library)),
        transcode,
    };

    let router = build_router(state);
    let listener = TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %listener.local_addr()?, "Servidor HTTP pronto");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Sinal de encerramento recebido; finalizando sabia-lab");
}
