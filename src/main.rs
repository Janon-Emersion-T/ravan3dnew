mod auth;
mod database;
use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tower_http::services::ServeDir;

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "application": "Ravan3D"}))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(auth::STUDIO_SOLID_WORKER_ARG))
    {
        return Ok(auth::studio_solid_worker()?);
    }
    serve()
}

#[tokio::main]
async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let pool = database::connect().await?;
    if std::env::args().nth(1).as_deref() == Some("bootstrap-admin") {
        return auth::bootstrap(&pool).await;
    }
    println!("PostgreSQL connected; migrations applied");
    tokio::spawn(auth::worker(pool.clone()));
    tokio::spawn(auth::commerce_worker(pool.clone()));
    tokio::spawn(auth::studio_worker(pool.clone()));
    let auth_routes = auth::routes(pool.clone());
    let app = Router::new()
        .merge(auth_routes)
        .route("/api/health", get(health))
        .route(
            "/api/ready",
            get(move || {
                let pool = pool.clone();
                async move {
                    match sqlx::query("SELECT 1").execute(&pool).await {
                        Ok(_) => axum::http::StatusCode::NO_CONTENT,
                        Err(_) => axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    }
                }
            }),
        )
        .fallback_service(ServeDir::new("public"));

    #[cfg(debug_assertions)]
    let app = app.layer(tower_livereload::LiveReloadLayer::new());

    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".to_owned());
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    println!("Ravan3D running at http://{}", listener.local_addr()?);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}
