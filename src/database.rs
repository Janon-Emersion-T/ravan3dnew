use sqlx::{PgPool, postgres::PgPoolOptions};

pub async fn connect() -> Result<PgPool, Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    let url = std::env::var("DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    crate::auth::bind_stripe_database(&pool).await?;
    Ok(pool)
}
