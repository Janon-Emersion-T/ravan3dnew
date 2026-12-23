use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tower_http::services::ServeDir;

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "application": "Ravan3D"}))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = Router::new()
        .route("/api/health", get(health))
        .fallback_service(ServeDir::new("public"));

    #[cfg(debug_assertions)]
    let app = app.layer(tower_livereload::LiveReloadLayer::new());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("Ravan3D running at http://127.0.0.1:3000");
    axum::serve(listener, app).await?;
    Ok(())
}
