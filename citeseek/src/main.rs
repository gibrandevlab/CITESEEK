// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use citeseek::{Config, ServerOptions, start_server};

fn port_from_bind_addr(bind_addr: &str) -> u16 {
    bind_addr
        .rsplit(':')
        .next()
        .and_then(|port| port.trim().parse::<u16>().ok())
        .unwrap_or(8787)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "citeseek=info,axum=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let open_browser = std::env::args().skip(1).any(|arg| arg == "--browser");
    let config = Config::from_env();
    let missing = config.missing_required();
    if !missing.is_empty() {
        tracing::warn!(
            missing = ?missing,
            "variabel lingkungan belum diisi; fitur LLM tidak akan berjalan"
        );
    }
    let options = ServerOptions {
        data_dir: None,
        static_dir: None,
        port: port_from_bind_addr(&config.bind_addr),
    };
    let handle = start_server(config, options).await?;
    let url = handle.url().to_string();
    println!("CiteSeek: {url}");
    if open_browser {
        let _ = open::that(&url);
    }
    tokio::select! {
        result = handle.wait() => result,
        _ = tokio::signal::ctrl_c() => handle.shutdown().await,
    }
}
