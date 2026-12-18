mod app;
mod assets;
mod compress;
mod config;
mod copy;
mod create;
mod delete;
mod disk;
mod download;
mod entries;
mod extract;
mod folders;
mod format;
mod highlight;
mod home;
mod markdown;
mod paths;
mod preview;
mod reindex;
mod rename;
mod search;
mod state;
mod transfer;
mod upload;
mod urls;
mod view;

use std::process::ExitCode;

use topcoat::router::Router;

fn main() -> ExitCode {
    let config = match config::Config::parse() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };

    let state = match config.state.as_deref() {
        Some(path) => match state::State::open(path, &config.root) {
            Ok(state) => Some(state),
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let router = Router::builder()
        .with(app::App::new(config.root, state))
        .page(home::home)
        .route(assets::stylesheet)
        .route(assets::javascript)
        .route(assets::font)
        .route(create::mkdir)
        .route(create::create)
        .route(delete::delete)
        .route(upload::upload)
        .route(upload::upload_chunk)
        .route(upload::cancel_upload)
        .route(download::download)
        .route(download::raw)
        .route(transfer::transfer)
        .route(extract::extract)
        .route(compress::compress)
        .route(rename::rename)
        .route(search::search)
        .route(folders::browse)
        .route(reindex::reindex)
        .build();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    let result = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&config.listen)
            .await
            .unwrap_or_else(|error| {
                eprintln!("error: cannot listen on {}: {error}", config.listen);
                std::process::exit(1);
            });
        topcoat::serve(listener, router).await
    });
    if let Err(error) = result {
        eprintln!("server error: {error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
