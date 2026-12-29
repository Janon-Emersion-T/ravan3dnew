use super::*;

#[derive(Deserialize)]
struct Calculation {
    id: String,
    object: String,
    currency: String,
    livemode: bool,
    expires_at: i64,
    amount_total: i64,
    tax_amount_exclusive: i64,
    tax_amount_inclusive: i64,
}

pub(in crate::auth) struct TaxCheck {
    pub provider_id: String,
    pub expires_at: DateTime<Utc>,
}

pub(in crate::auth) struct Input<'a> {
    pub address: &'a addresses::Address,
    pub subtotal: i64,
    pub shipping: i64,
    pub expected_tax: i64,
    pub expected_total: i64,
    pub product_code: &'a str,
    pub shipping_code: &'a str,
}

pub(in crate::auth) fn configured() -> bool {
    stripe::Stripe::configured().is_some()
}

pub(in crate::auth) fn code(value: &str) -> bool {
    value
        .strip_prefix("txcd_")
        .is_some_and(|v| v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()))
}

pub(in crate::auth) async fn check(input: Input<'_>) -> Result<TaxCheck> {
    with_gateway(&stripe::Stripe::configured().ok_or(OFFLINE)?, input).await
}

async fn with_gateway(gateway: &stripe::Stripe, input: Input<'_>) -> Result<TaxCheck> {
    let addr = input.address;
    let form = {
        let mut encoded = reqwest::Url::parse("https://api.stripe.com").map_err(|_| GATEWAY)?;
        {
            let mut form = encoded.query_pairs_mut();
            form.append_pair("currency", "cad")
                .append_pair("customer_details[address][country]", "CA")
                .append_pair("customer_details[address][line1]", &addr.line1)
                .append_pair("customer_details[address][line2]", &addr.line2)
                .append_pair("customer_details[address][city]", &addr.city)
                .append_pair("customer_details[address][state]", &addr.province)
                .append_pair("customer_details[address][postal_code]", &addr.postal_code)
                .append_pair("customer_details[address_source]", "shipping")
                .append_pair("line_items[0][reference]", "catalog_delivery")
                .append_pair("line_items[0][amount]", &input.subtotal.to_string())
                .append_pair("line_items[0][tax_code]", input.product_code)
                .append_pair("line_items[0][tax_behavior]", "exclusive")
                .append_pair("shipping_cost[amount]", &input.shipping.to_string())
                .append_pair("shipping_cost[tax_code]", input.shipping_code)
                .append_pair("shipping_cost[tax_behavior]", "exclusive");
        }
        encoded.query().unwrap_or_default().to_owned()
    };
    let response: Calculation = stripe::decode(
        gateway
            .request(reqwest::Method::POST, "/tax/calculations")?
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form),
    )
    .await?;
    let expires_at = DateTime::from_timestamp(response.expires_at, 0)
        .filter(|t| *t > Utc::now())
        .ok_or(GATEWAY)?;
    if response.object != "tax.calculation"
        || response.livemode != stripe::livemode()
        || response.currency != "cad"
        || !response.id.strip_prefix("taxcalc_").is_some_and(|v| {
            !v.is_empty() && v.len() <= 180 && v.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        || response.tax_amount_inclusive != 0
    {
        return Err(GATEWAY);
    }
    if response.tax_amount_exclusive != input.expected_tax
        || response.amount_total != input.expected_total
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "The configured tax and Stripe Tax differ. Staff must review this destination",
        ));
    }
    Ok(TaxCheck {
        provider_id: response.id,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stripe_tax_posts_canadian_destination_and_validates_the_calculated_total() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Box::leak(format!("http://{}", listener.local_addr().unwrap()).into_boxed_str());
        let mock = Router::new().route(
            "/tax/calculations",
            post(|body: String| async move {
                let url = reqwest::Url::parse(&format!("http://localhost/?{body}")).unwrap();
                let fields = url
                    .query_pairs()
                    .collect::<std::collections::HashMap<_, _>>();
                assert_eq!(fields["customer_details[address][country]"], "CA");
                assert_eq!(fields["customer_details[address][state]"], "ON");
                assert_eq!(fields["customer_details[address_source]"], "shipping");
                assert_eq!(fields["line_items[0][amount]"], "2300");
                assert_eq!(fields["shipping_cost[amount]"], "923");
                Json(
                    json!({"id":"taxcalc_Fixture","object":"tax.calculation","livemode":false,
                "currency":"cad","expires_at":Utc::now().timestamp()+900,"amount_total":3642,
                "tax_amount_exclusive":419,"tax_amount_inclusive":0}),
                )
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let address = addresses::Address {
            label: "Fixture".into(),
            recipient: "Fixture".into(),
            line1: "1 Fixture Street".into(),
            line2: String::new(),
            city: "Toronto".into(),
            province: "ON".into(),
            postal_code: "M5V 1A1".into(),
            notes: String::new(),
            is_default: false,
        };
        let input = |expected_tax| Input {
            address: &address,
            subtotal: 2300,
            shipping: 923,
            expected_tax,
            expected_total: 3642,
            product_code: "txcd_99999999",
            shipping_code: "txcd_92010001",
        };
        let gateway = stripe::Stripe::fixture(base);
        assert_eq!(
            with_gateway(&gateway, input(419))
                .await
                .unwrap()
                .provider_id,
            "taxcalc_Fixture"
        );
        assert!(matches!(
            with_gateway(&gateway, input(418)).await,
            Err(Error(StatusCode::CONFLICT, _))
        ));
        server.abort();
    }
}
