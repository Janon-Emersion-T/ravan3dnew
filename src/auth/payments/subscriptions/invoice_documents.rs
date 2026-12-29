use super::*;

#[derive(FromRow)]
struct InvoiceOwner {
    stripe_subscription: String,
    stripe_customer: String,
    paid_cents: i32,
}

async fn owner(db: &PgPool, user: Uuid, invoice: &str) -> Result<InvoiceOwner> {
    if !provider_id(invoice, "in_") {
        return Err(MISSING);
    }
    sqlx::query_as(
        "SELECT s.stripe_subscription,s.stripe_customer,i.paid_cents
         FROM membership_subscription_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
         WHERE s.user_id=$1 AND i.invoice_id=$2
           AND s.stripe_subscription IS NOT NULL AND s.stripe_customer IS NOT NULL",
    )
    .bind(user)
    .bind(invoice)
    .fetch_optional(db)
    .await?
    .ok_or(MISSING)
}

fn validated_url(invoice: &Value, id: &str, owner: &InvoiceOwner) -> Result<Url> {
    if invoice["id"] != id
        || invoice["livemode"] != stripe::livemode()
        || invoice["currency"] != "cad"
        || invoice["status"] != "paid"
        || invoice["amount_paid"] != owner.paid_cents
        || invoice["customer"] != owner.stripe_customer
        || string(invoice, "/parent/subscription_details/subscription")?
            != owner.stripe_subscription
    {
        return Err(GATEWAY);
    }
    let url = Url::parse(invoice["invoice_pdf"].as_str().ok_or(MISSING)?).map_err(|_| GATEWAY)?;
    if url.scheme() != "https"
        || url.host_str() != Some("pay.stripe.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url.path().starts_with("/invoice/")
        || !url.path().ends_with("/pdf")
    {
        return Err(GATEWAY);
    }
    Ok(url)
}

async fn provider_pdf(stripe: &stripe::Stripe, id: &str, owner: &InvoiceOwner) -> Result<Url> {
    let invoice: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/invoices/{id}"))?).await?;
    validated_url(&invoice, id, owner)
}

async fn download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(invoice): Path<String>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let owner = owner(&db, user, &invoice).await?;
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let url = provider_pdf(&stripe, &invoice, &owner).await?;
    Ok(private(json!({"url":url.as_str()})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/account/membership/invoices/{invoice}/pdf",
        post(download),
    )
}

#[cfg(test)]
pub(super) async fn verify_fixture(pool: &PgPool, stripe: &stripe::Stripe, account: Uuid) {
    let invoice = "in_Fixture";
    assert!(owner(pool, Uuid::nil(), invoice).await.is_err());
    let owner = owner(pool, account, invoice).await.unwrap();
    let url = provider_pdf(stripe, invoice, &owner).await.unwrap();
    assert_eq!(
        url.as_str(),
        "https://pay.stripe.com/invoice/acct_Fixture/test_Paid/pdf?s=ap"
    );
    let mut response = json!({"id":invoice,"customer":"cus_Fixture","status":"paid", "amount_paid":1050,
        "livemode":false,"currency":"cad","parent":{"subscription_details":{"subscription":"sub_Fixture"}},
        "invoice_pdf":"https://pay.stripe.com.example.test/invoice/acct_Fixture/test_Paid/pdf"});
    assert!(validated_url(&response, invoice, &owner).is_err());
    response["invoice_pdf"] = json!(url.as_str());
    response["customer"] = json!("cus_Other");
    assert!(validated_url(&response, invoice, &owner).is_err());
}
