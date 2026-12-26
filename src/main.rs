mod auth;
mod database;
use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tower_http::services::ServeDir;

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "application": "Ravan3D"}))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pool = database::connect().await?;
    if std::env::args().nth(1).as_deref() == Some("bootstrap-admin") {
        return auth::bootstrap(&pool).await;
    }
    println!("PostgreSQL connected; migrations applied");
    tokio::spawn(auth::worker(pool.clone()));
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("Ravan3D running at http://127.0.0.1:3000");
    axum::serve(listener, app).await?;
    Ok(())
}
