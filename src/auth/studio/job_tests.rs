use super::*;
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone)]
struct Fixture {
    base: String,
    task: Uuid,
    asset: Vec<u8>,
    called: Arc<AtomicUsize>,
    unknown: Arc<AtomicBool>,
}

async fn moderation() -> Json<Value> {
    Json(json!({"results":[{"flagged":false}]}))
}
async fn response(Json(input): Json<Value>) -> Json<Value> {
    let schema = &input["text"]["format"]["schema"]["properties"];
    let data = if schema.get("reply").is_some() {
        assert_eq!(input["max_output_tokens"], 160);
        json!({"decision":"allow","reply":"How wide should the pen tray be?","summary":"A desktop pen tray",
            "specification":{"product_name":"Pen tray","height_mm":24,"material":"PLA"},"ready_for_generation":false})
    } else {
        json!({"decision":"allow"})
    };
    Json(
        json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":data.to_string()}]}],
        "usage":{"input_tokens":200,"output_tokens":40}}),
    )
}
async fn create(State(f): State<Fixture>, Json(input): Json<Value>) -> (StatusCode, Json<Value>) {
    assert_eq!(input["model"], "v3.5-20261108");
    assert_eq!(input["texture"], false);
    assert!(input["prompt"].as_str().unwrap().contains("Height: 24 mm"));
    f.called.fetch_add(1, Ordering::SeqCst);
    if f.unknown.load(Ordering::SeqCst) {
        return (StatusCode::BAD_GATEWAY, Json(json!({})));
    }
    (
        StatusCode::OK,
        Json(json!({"code":0,"data":{"task_id":f.task}})),
    )
}
async fn result(State(f): State<Fixture>, Path(id): Path<Uuid>) -> Json<Value> {
    assert_eq!(f.task, id);
    Json(
        json!({"code":0,"data":{"task_id":id,"status":"success","progress":100,
        "output":{"model_url":format!("{}/asset",f.base)},"credits_consumed":30,"cost_amount":"0.30","currency":"USD"}}),
    )
}
async fn asset(State(f): State<Fixture>) -> Vec<u8> {
    f.asset
}

async fn provision(db: &PgPool) -> (Uuid, Uuid) {
    for provider in ["openai", "tripo"] {
        let key = "inert-local-provider-fixture";
        let (nonce, contents) = credentials::seal(provider, key).unwrap();
        assert!(
            !contents
                .windows(key.len())
                .any(|part| part == key.as_bytes())
        );
        let version:i64=sqlx::query_scalar(
            "INSERT INTO studio_credentials(provider,nonce,sealed) VALUES($1,$2,$3) RETURNING version",
        ).bind(provider).bind(nonce.to_vec()).bind(contents).fetch_one(db).await.unwrap();
        sqlx::query("UPDATE studio_providers SET enabled=true,credential_version=$2,daily_micros=10000,
                      monthly_micros=10000,customer_daily_micros=10000,reserve_micros=100 WHERE name=$1")
            .bind(provider).bind(version).execute(db).await.unwrap();
    }
    let user = Uuid::new_v4();
    let project = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name,email_verified_at) VALUES($1,'studio@example.test','unused','Fixture',now())")
        .bind(user).execute(db).await.unwrap();
    sqlx::query(
        "INSERT INTO studio_projects(id,user_id,title,method,specification)
        VALUES($1,$2,'Pen tray','text','{\"product_name\":\"Pen tray\",\"height_mm\":24}')",
    )
    .bind(project)
    .bind(user)
    .execute(db)
    .await
    .unwrap();
    (user, project)
}
fn request(id: Uuid, prompt: &str) -> Generate {
    Generate {
        id,
        revision: 1,
        operation: "text".into(),
        prompt: prompt.into(),
        references: vec![],
        confirmed: true,
        repeat: false,
        authorized_units: None,
        promo_code: None,
        promotion_version: None,
        automatic: false,
        processing: None,
    }
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires isolated PostgreSQL and a disposable STUDIO_MASTER_KEY"]
async fn mocked_job_lifecycle_credit_budget_and_recovery(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let a = [0., 0., 0.];
    let b = [1., 0., 0.];
    let c = [0., 1., 0.];
    let d = [0., 0., 1.];
    let fixture = Fixture {
        base: base.clone(),
        task: Uuid::new_v4(),
        asset: geometry::encode_glb(&vec![[a, c, b], [a, b, d], [b, c, d], [c, a, d]]).unwrap(),
        called: Arc::new(AtomicUsize::new(0)),
        unknown: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/moderations", post(moderation))
        .route("/responses", post(response))
        .route(
            "/responses/input_tokens",
            post(|Json(body): Json<Value>| async move {
                assert!(body.get("instructions").is_some());
                assert!(body.pointer("/text/format/schema").is_some());
                assert!(body.get("store").is_none() && body.get("max_output_tokens").is_none());
                Json(json!({"object":"response.input_tokens","input_tokens":200}))
            }),
        )
        .route("/generation/text-to-model", post(create))
        .route("/tasks/{id}", get(result))
        .route("/asset", get(asset))
        .with_state(fixture.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    provider::MOCK_BASE
        .scope(base, async {
            let api = provider::Api::openai("inert-local-provider-fixture", 5);
            let mut design_request = provider::DesignRequest::new(
                provider::DesignInput {
                    model: provider::OPENAI_MODELS[0],
                    style: "concise",
                    text: "A pen tray",
                    summary: "",
                    specification: json!({}),
                    images: &[],
                },
                1800,
            );
            assert_eq!(api.input_tokens(&design_request).await.unwrap(), 200);
            design_request.limit_output(160);
            let answer = api.design(design_request).await.unwrap();
            assert_eq!(answer.specification["height_mm"], 24);
            assert!(!answer.ready_for_generation);
            let first = Uuid::new_v4();
            let same = Uuid::new_v4();
            let prompt = "A rectangular desktop pen tray";
            let (one, two) = tokio::join!(
                enqueue(&pool, user, project, request(first, prompt)),
                enqueue(&pool, user, project, request(same, prompt))
            );
            let id = one.unwrap();
            assert_eq!(two.unwrap(), id);
            let unreported_cost: Option<String> = sqlx::query_scalar(
                "SELECT trunc(f.amount_micros)::text FROM commerce_financial_activity f
                 JOIN studio_jobs j ON f.reference=j.usage_id::text
                 WHERE f.kind='provider_expense' AND j.id=$1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(unreported_cost.is_none());
            let initial = claim(&pool).await.unwrap().unwrap();
            assert_eq!(initial.status, "queued");
            process(&pool, &initial).await.unwrap();
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1")
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
            let next = claim(&pool).await.unwrap().unwrap();
            assert_eq!(next.status, "submitted");
            process(&pool, &next).await.unwrap();
            assert_eq!(fixture.called.load(Ordering::SeqCst), 1);
            let (state, credit): (String, String) =
                sqlx::query_as("SELECT status,credit_state FROM studio_jobs WHERE id=$1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(state, "review");
            assert_eq!(credit, "spent");

            let provider_cost: (String, String) = sqlx::query_as(
                "SELECT f.currency,trunc(f.amount_micros)::text FROM commerce_financial_activity f
                 JOIN studio_jobs j ON f.reference=j.usage_id::text
                 WHERE f.kind='provider_expense' AND j.id=$1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(provider_cost, ("USD".into(), "300000".into()));

            for (customer, finance) in [(Some(user), false), (None, false), (None, true)] {
                let detail = projects::detail(&pool, project, customer, finance)
                    .await
                    .unwrap();
                let bytes = axum::body::to_bytes(detail.into_body(), 1024 * 1024)
                    .await
                    .unwrap();
                let detail: Value = serde_json::from_slice(&bytes).unwrap();
                let job = &detail["jobs"][0];
                assert_eq!(detail["can_manage_usage"], finance);
                assert_eq!(
                    job["credit_state"].as_str(),
                    customer.is_none().then_some("spent")
                );
                assert_eq!(job["estimated_micros"].as_i64(), finance.then_some(100));
                assert_eq!(job["provider_cost"].as_str(), finance.then_some("0.30"));
            }
            let counts: (i64, i64) = sqlx::query_as(
                "SELECT (SELECT count(*) FROM studio_versions WHERE project_id=$1),
                    (SELECT count(*) FROM studio_credit_events WHERE job_id=$2)",
            )
            .bind(project)
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(counts, (1, 2));
            assert_eq!(
                enqueue(
                    &pool,
                    user,
                    project,
                    request(Uuid::new_v4(), "Another pen tray")
                )
                .await
                .unwrap_err()
                .0,
                StatusCode::PAYMENT_REQUIRED
            );

            sqlx::query("UPDATE studio_settings SET free_allowance=3")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("UPDATE studio_providers SET daily_micros=100 WHERE name='tripo'")
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(
                enqueue(&pool, user, project, request(Uuid::new_v4(), "Second tray"))
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::TOO_MANY_REQUESTS
            );
            sqlx::query("UPDATE studio_providers SET daily_micros=10000 WHERE name='tripo'")
                .execute(&pool)
                .await
                .unwrap();
            let disabled = Uuid::new_v4();
            enqueue(&pool, user, project, request(disabled, "A disabled tray"))
                .await
                .unwrap();
            sqlx::query("UPDATE studio_providers SET text_enabled=false WHERE name='tripo'")
                .execute(&pool)
                .await
                .unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap())
                .await
                .unwrap();
            let (state, credit): (String, String) =
                sqlx::query_as("SELECT status,credit_state FROM studio_jobs WHERE id=$1")
                    .bind(disabled)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!((state.as_str(), credit.as_str()), ("failed", "released"));
            assert_eq!(fixture.called.load(Ordering::SeqCst), 1);
            sqlx::query("UPDATE studio_providers SET text_enabled=true WHERE name='tripo'")
                .execute(&pool)
                .await
                .unwrap();
            fixture.unknown.store(true, Ordering::SeqCst);
            let ambiguous = Uuid::new_v4();
            enqueue(&pool, user, project, request(ambiguous, "A different tray"))
                .await
                .unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap())
                .await
                .unwrap();
            assert!(claim(&pool).await.unwrap().is_none());
            assert_eq!(fixture.called.load(Ordering::SeqCst), 2);
            let (state, credit): (String, String) =
                sqlx::query_as("SELECT status,credit_state FROM studio_jobs WHERE id=$1")
                    .bind(ambiguous)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!((state.as_str(), credit.as_str()), ("reconcile", "reserved"));
            sqlx::query(
                "UPDATE studio_jobs SET status='failed',credit_state='released' WHERE id=$1",
            )
            .bind(ambiguous)
            .execute(&pool)
            .await
            .unwrap();

            let restart = Uuid::new_v4();
            enqueue(&pool, user, project, request(restart, "A shallow tray"))
                .await
                .unwrap();
            let dropped_worker = claim(&pool).await.unwrap().unwrap();
            assert_eq!(dropped_worker.id, restart);
            sqlx::query("UPDATE studio_jobs SET lease_until=now()-interval '1 minute' WHERE id=$1")
                .bind(restart)
                .execute(&pool)
                .await
                .unwrap();
            let recovered = claim(&pool).await.unwrap().unwrap();
            assert_eq!(recovered.status, "submitting");
            process(&pool, &recovered).await.unwrap();
            assert_eq!(fixture.called.load(Ordering::SeqCst), 2);
            assert!(claim(&pool).await.unwrap().is_none());
        })
        .await;
    server.abort();
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires isolated PostgreSQL and a disposable STUDIO_MASTER_KEY"]
async fn automatic_generation_requires_opt_in_readiness_and_a_free_allowance(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    let key = Uuid::new_v4();
    assert!(
        auto_enqueue(&pool, user, project, key, 1, "text", vec![])
            .await
            .is_err()
    );
    sqlx::query("UPDATE studio_settings SET generation_mode='automatic'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        auto_enqueue(&pool, user, project, key, 1, "text", vec![])
            .await
            .is_err()
    );
    sqlx::query("UPDATE studio_projects SET generation_opt_in=true WHERE id=$1")
        .bind(project)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        auto_enqueue(&pool, user, project, key, 1, "text", vec![])
            .await
            .is_err()
    );
    sqlx::query("UPDATE studio_projects SET specification=specification || $2::jsonb WHERE id=$1")
        .bind(project).bind(r#"{"purpose":"Store pens","functional_requirements":"Keep three pens from rolling off the desk"}"#)
        .execute(&pool).await.unwrap();

    sqlx::query("UPDATE studio_settings SET free_allowance=0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason) VALUES($1,$2,$2,2,'Fixture')")
        .bind(Uuid::new_v4()).bind(user).execute(&pool).await.unwrap();
    assert!(matches!(
        auto_enqueue(&pool, user, project, key, 1, "text", vec![]).await,
        Err(Error(StatusCode::PAYMENT_REQUIRED, _))
    ));
    sqlx::query("UPDATE studio_settings SET free_allowance=1")
        .execute(&pool)
        .await
        .unwrap();
    let (first, duplicate) = tokio::join!(
        auto_enqueue(&pool, user, project, key, 1, "text", vec![]),
        auto_enqueue(&pool, user, project, Uuid::new_v4(), 1, "text", vec![])
    );
    assert_eq!(first.unwrap(), duplicate.unwrap());
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(cost::allowance(&mut tx, user).await.unwrap(), (0, 2));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires isolated PostgreSQL and a disposable STUDIO_MASTER_KEY"]
async fn automatic_reference_generation_enforces_readiness_budget_and_replay(pool: PgPool) {
    use axum::extract::OriginalUri;
    async fn create_reference(
        OriginalUri(uri): OriginalUri,
        State(f): State<Fixture>,
        Json(input): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let task = if uri.path().contains("multiview") {
            assert_eq!(input["inputs"][0]["front"], "private-fixture-file");
            assert_eq!(input["inputs"][1]["right"], "private-fixture-file");
            Uuid::from_u128(2)
        } else {
            assert_eq!(input["input"], "private-fixture-file");
            Uuid::from_u128(1)
        };
        f.called.fetch_add(1, Ordering::SeqCst);
        if f.unknown.load(Ordering::SeqCst) {
            (StatusCode::BAD_GATEWAY, Json(json!({})))
        } else {
            (
                StatusCode::OK,
                Json(json!({"code":0,"data":{"task_id":task}})),
            )
        }
    }
    async fn model_status(State(f): State<Fixture>, Path(id): Path<Uuid>) -> Json<Value> {
        Json(
            json!({"code":0,"data":{"task_id":id,"status":"success","progress":100,
            "output":{"model_url":format!("{}/asset",f.base)}}}),
        )
    }
    let (user, project) = provision(&pool).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (a, b, c, d) = ([0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
    let fixture = Fixture {
        base: base.clone(),
        task: Uuid::from_u128(1),
        asset: geometry::encode_glb(&vec![[a, c, b], [a, b, d], [b, c, d], [c, a, d]]).unwrap(),
        called: Arc::new(AtomicUsize::new(0)),
        unknown: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/moderations", post(moderation))
        .route("/responses", post(response))
        .route(
            "/files",
            post(|| async { Json(json!({"code":0,"data":{"file_token":"private-fixture-file"}})) }),
        )
        .route("/generation/image-to-model", post(create_reference))
        .route("/generation/multiview-to-model", post(create_reference))
        .route("/tasks/{id}", get(model_status))
        .route("/asset", get(asset))
        .with_state(fixture.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    sqlx::query(
        "UPDATE studio_settings SET generation_mode='automatic',free_allowance=3,
        required_design_questions_by_method=$1",
    )
    .bind(json!({"image":{"width_mm":"How wide?"}}))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE studio_projects SET method='image',generation_opt_in=true,
        specification=specification || $1",
    )
    .bind(json!({"purpose":"Store pens","functional_requirements":"Hold three pens"}))
    .execute(&pool)
    .await
    .unwrap();
    let references = [Uuid::new_v4(), Uuid::new_v4()];
    for id in references {
        sqlx::query(
            "INSERT INTO studio_files(id,project_id,kind,name,mime,contents)
            VALUES($1,$2,'reference','fixture.png','image/png',$3)",
        )
        .bind(id)
        .bind(project)
        .bind(vec![1_u8, 2, 3])
        .execute(&pool)
        .await
        .unwrap();
    }
    let selected = |method| {
        let mut items = vec![Ref {
            id: references[0],
            view: "front".into(),
        }];
        if method == "multiview" {
            items.push(Ref {
                id: references[1],
                view: "right".into(),
            });
        }
        items
    };
    let submit = |method| {
        auto_enqueue(
            &pool,
            user,
            project,
            Uuid::new_v4(),
            1,
            method,
            selected(method),
        )
    };
    assert!(matches!(
        submit("image").await,
        Err(Error(StatusCode::CONFLICT, _))
    ));
    sqlx::query("UPDATE studio_projects SET specification=specification||$1")
        .bind(json!({"width_mm":50}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE studio_providers SET enabled=false WHERE name='tripo'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        submit("image").await,
        Err(Error(StatusCode::SERVICE_UNAVAILABLE, _))
    ));
    sqlx::query("UPDATE studio_providers SET enabled=true,daily_micros=1 WHERE name='tripo'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        submit("image").await,
        Err(Error(StatusCode::TOO_MANY_REQUESTS, _))
    ));
    sqlx::query("UPDATE studio_providers SET daily_micros=10000 WHERE name='tripo'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        auto_enqueue(
            &pool,
            user,
            project,
            Uuid::new_v4(),
            1,
            "image",
            vec![Ref {
                id: Uuid::new_v4(),
                view: "front".into()
            }]
        )
        .await,
        Err(Error(StatusCode::NOT_FOUND, _))
    ));
    provider::MOCK_BASE.scope(base,async{
        for method in ["image","multiview"] {
            sqlx::query("UPDATE studio_projects SET method=$1").bind(method).execute(&pool).await.unwrap();
            let (first,duplicate)=tokio::join!(submit(method),submit(method));
            let id=first.unwrap();
            assert_eq!(duplicate.unwrap(),id);
            process(&pool,&claim(&pool).await.unwrap().unwrap()).await.unwrap();
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1").bind(id).execute(&pool).await.unwrap();
            process(&pool,&claim(&pool).await.unwrap().unwrap()).await.unwrap();
            let state:(String,String,bool)=sqlx::query_as("SELECT status,credit_state,uses_free_allowance FROM studio_jobs WHERE id=$1")
                .bind(id).fetch_one(&pool).await.unwrap();
            assert_eq!(state,("review".into(),"spent".into(),true));
        }
        sqlx::query("UPDATE studio_settings SET free_allowance=2").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason) VALUES($1,$2,$2,2,'Fixture')")
            .bind(Uuid::new_v4()).bind(user).execute(&pool).await.unwrap();
        sqlx::query("UPDATE studio_projects SET specification=specification||$1").bind(json!({"width_mm":60}))
            .execute(&pool).await.unwrap();
        assert!(matches!(submit("multiview").await,Err(Error(StatusCode::PAYMENT_REQUIRED,_))));
        sqlx::query("UPDATE studio_settings SET free_allowance=3").execute(&pool).await.unwrap();
        fixture.unknown.store(true,Ordering::SeqCst);
        let ambiguous=submit("multiview").await.unwrap();
        process(&pool,&claim(&pool).await.unwrap().unwrap()).await.unwrap();
        assert_eq!(submit("multiview").await.unwrap(),ambiguous);
        let status:String=sqlx::query_scalar("SELECT status FROM studio_jobs WHERE id=$1").bind(ambiguous)
            .fetch_one(&pool).await.unwrap();
        assert_eq!(status,"reconcile");
        assert_eq!(fixture.called.load(Ordering::SeqCst),3);
        let mut tx=pool.begin().await.unwrap();
        assert_eq!(cost::allowance(&mut tx,user).await.unwrap().1,2);
    }).await;
    server.abort();
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires isolated PostgreSQL"]
async fn retention_uses_a_timestamp_instead_of_the_customer_title(pool: PgPool) {
    let user = Uuid::new_v4();
    let project = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,'retention@example.test','unused','Fixture')")
        .bind(user).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO studio_projects(id,user_id,title,method,state,updated_at) VALUES($1,$2,'Deleted project','image','deleted',now()-interval '91 days')")
        .bind(project).bind(user).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO studio_files(id,project_id,kind,name,mime,contents) VALUES($1,$2,'reference','reference.png','image/png',$3)")
        .bind(Uuid::new_v4()).bind(project).bind(vec![1_u8]).execute(&pool).await.unwrap();

    files::cleanup(&pool).await.unwrap();
    let (purged, files): (bool, i64) = sqlx::query_as(
        "SELECT purged_at IS NOT NULL,(SELECT count(*) FROM studio_files WHERE project_id=$1)
         FROM studio_projects WHERE id=$1",
    )
    .bind(project)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((purged, files), (true, 0));
    files::cleanup(&pool).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL and a test Studio master key"]
async fn operation_prices_reserve_multiple_grants_and_preserve_exact_balances(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    sqlx::query("UPDATE studio_settings SET free_allowance=0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE studio_generation_prices SET credit_units=4 WHERE operation='text' AND user_id IS NULL")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO studio_generation_prices(user_id,operation,credit_units) VALUES($1,'text',3)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    for amount in [1, 2] {
        sqlx::query("INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason) VALUES($1,$2,$2,$3,'Fixture')")
            .bind(Uuid::new_v4()).bind(user).bind(amount).execute(&pool).await.unwrap();
    }
    assert!(matches!(
        enqueue(&pool, user, project, request(Uuid::new_v4(), "Text design")).await,
        Err(Error(StatusCode::CONFLICT, _))
    ));
    let build = || {
        let mut input = request(Uuid::new_v4(), "Text design");
        input.authorized_units = Some(3);
        input
    };
    let (one, two) = tokio::join!(
        enqueue(&pool, user, project, build()),
        enqueue(&pool, user, project, build())
    );
    let id = one.unwrap();
    assert_eq!(id, two.unwrap());
    let allocations:Vec<i32>=sqlx::query_scalar("SELECT credit_units FROM studio_job_credit_allocations WHERE job_id=$1 ORDER BY credit_units")
        .bind(id).fetch_all(&pool).await.unwrap();
    assert_eq!(allocations, vec![1, 2]);
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(cost::allowance(&mut tx, user).await.unwrap(), (0, 0));
    cost::credit(&mut tx, id, "release", None, None)
        .await
        .unwrap();
    assert_eq!(cost::allowance(&mut tx, user).await.unwrap(), (0, 3));
    cost::credit(&mut tx, id, "release", None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let restored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM studio_notifications WHERE user_id=$1 AND event='credit_restored' AND event_key=$2",
    ).bind(user).bind(format!("credit-restored:{id}")).fetch_one(&pool).await.unwrap();
    assert_eq!(restored, 1);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL and a test Studio master key"]
async fn generation_codes_reserve_one_redemption_without_spending_free_allowances(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    sqlx::query("UPDATE studio_settings SET free_allowance=0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE studio_generation_prices SET credit_units=CASE operation WHEN 'text' THEN 4 ELSE 5 END
                 WHERE operation IN ('text','regeneration') AND user_id IS NULL")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO promotion_codes(id,code,enabled,kind,amount,membership_stack,max_uses,max_per_customer,actor,scopes)
        VALUES(gen_random_uuid(),'FREE-GENERATION',true,'fixed',4,false,1,1,$1,ARRAY['generation']),
              (gen_random_uuid(),'HALF-REGEN',true,'percent',5000,false,1,1,$1,ARRAY['regeneration'])")
        .bind(user).execute(&pool).await.unwrap();

    let version = {
        let mut tx = pool.begin().await.unwrap();
        let quote =
            generation_prices::quote(&mut tx, user, "text", false, Some("FREE-GENERATION"), false)
                .await
                .unwrap();
        assert_eq!(quote.charge, 0);
        assert!(
            generation_prices::quote(
                &mut tx,
                user,
                "regeneration",
                false,
                Some("FREE-GENERATION"),
                false
            )
            .await
            .is_err()
        );
        assert_eq!(
            generation_prices::quote(
                &mut tx,
                user,
                "regeneration",
                false,
                Some("HALF-REGEN"),
                false
            )
            .await
            .unwrap()
            .charge,
            2
        );
        assert!(
            generation_prices::quote(&mut tx, user, "text", true, Some("FREE-GENERATION"), false)
                .await
                .is_err()
        );
        promotions::version(quote.promotion.as_ref()).unwrap()
    };
    let attempt = || {
        let mut input = request(Uuid::new_v4(), "Promotion fixture");
        input.authorized_units = Some(0);
        input.promo_code = Some("FREE-GENERATION".into());
        input.promotion_version = version.clone();
        input
    };
    let mut stale = attempt();
    stale.promotion_version = None;
    assert!(enqueue(&pool, user, project, stale).await.is_err());
    let (first, replay) = tokio::join!(
        enqueue(&pool, user, project, attempt()),
        enqueue(&pool, user, project, attempt())
    );
    let id = first.unwrap();
    assert_eq!(id, replay.unwrap());
    let mut tx = pool.begin().await.unwrap();
    assert!(
        generation_prices::quote(&mut tx, user, "text", false, Some("FREE-GENERATION"), false)
            .await
            .is_err()
    );
    sqlx::query("UPDATE studio_settings SET free_allowance=1")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(cost::allowance(&mut tx, user).await.unwrap(), (1, 0));
    let redemptions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commerce_promotion_redemptions WHERE studio_job_id=$1 AND order_id IS NULL",
    ).bind(id).fetch_one(&mut *tx).await.unwrap();
    assert_eq!(redemptions, 1);
    cost::credit(&mut tx, id, "release", None, None)
        .await
        .unwrap();
    assert!(
        generation_prices::quote(&mut tx, user, "text", false, Some("FREE-GENERATION"), false)
            .await
            .is_ok()
    );
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL and a test Studio master key"]
async fn assistant_project_budget_reserves_tokens_before_concurrent_responses(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let third = Uuid::new_v4();
    let mut tx = pool.begin().await.unwrap();
    cost::policy_lock(&mut tx).await.unwrap();
    cost::reserve(&mut tx, "openai", "conversation", user, project, first)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (a, b) = tokio::join!(
        assistant_budget::reserve(&pool, project, first, 600, 200, 1800),
        assistant_budget::reserve(&pool, project, first, 600, 200, 1800)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(a.or(b).unwrap(), 400);
    let mut tx = pool.begin().await.unwrap();
    cost::settle(
        &mut tx,
        first,
        "accounted",
        Some(provider::Tokens {
            input_tokens: 200,
            output_tokens: 40,
        }),
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    cost::policy_lock(&mut tx).await.unwrap();
    cost::reserve(&mut tx, "openai", "conversation", user, project, second)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        assistant_budget::reserve(&pool, project, second, 600, 200, 1800)
            .await
            .unwrap(),
        160
    );
    let mut tx = pool.begin().await.unwrap();
    cost::settle(&mut tx, second, "uncertain", None, None)
        .await
        .unwrap();
    cost::policy_lock(&mut tx).await.unwrap();
    cost::reserve(&mut tx, "openai", "conversation", user, project, third)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        assistant_budget::reserve(&pool, project, third, 600, 200, 1800)
            .await
            .is_err()
    );
    let mut tx = pool.begin().await.unwrap();
    cost::settle(&mut tx, second, "released", None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        assistant_budget::reserve(&pool, project, third, 600, 200, 1800)
            .await
            .unwrap(),
        160
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL and a test Studio master key"]
async fn processing_requires_approved_input_and_protects_converted_downloads(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    sqlx::query("UPDATE studio_providers SET retopology_enabled=true,format_conversion_enabled=true,print_check_enabled=true,print_repair_enabled=true WHERE name='tripo'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO studio_generation_prices(operation,credit_units) VALUES('retopology',3),('format_conversion',1),('print_repair',1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason) VALUES($1,$2,$2,4,'Fixture')")
        .bind(Uuid::new_v4()).bind(user).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO promotion_codes(id,code,enabled,kind,amount,membership_stack,max_per_customer,actor,scopes)
        VALUES(gen_random_uuid(),'RETOTOOL',true,'fixed',1,false,1,$1,ARRAY['processing'])")
        .bind(user).execute(&pool).await.unwrap();

    let (a, b, c, d) = ([0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
    let mesh = vec![[a, c, b], [a, b, d], [b, c, d], [c, a, d]];
    let bytes = geometry::encode_glb(&mesh).unwrap();
    let mut tx = pool.begin().await.unwrap();
    let p = projects::lock(&mut tx, project, user).await.unwrap();
    let file = Uuid::new_v4();
    files::store(
        &mut tx,
        project,
        file,
        "uploaded",
        files::File {
            name: "Fixture.glb".into(),
            mime: "model/gltf-binary".into(),
            contents: bytes.clone(),
        },
    )
    .await
    .unwrap();
    let version = files::version(
        &mut tx,
        &p,
        file,
        None,
        json!({}),
        &geometry::analyse(&mesh, "model units").unwrap(),
    )
    .await
    .unwrap();
    let (initial_free, _) = cost::allowance(&mut tx, user).await.unwrap();
    let quote = generation_prices::quote(
        &mut tx,
        user,
        "retopology",
        initial_free > 0,
        Some("RETOTOOL"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(quote.charge, 2);
    let stamp = promotions::version(quote.promotion.as_ref()).unwrap();
    tx.commit().await.unwrap();

    let payload = |id: Uuid, version: Uuid| {
        serde_json::from_value::<processing::Request>(json!({
            "id":id,"revision":1,"version":version,"operation":"retopology","face_limit":2000,
            "authorized_units":2,"promo_code":"RETOTOOL","promotion_version":stamp,"consent":true,
        }))
        .unwrap()
    };
    assert!(
        enqueue_processing(&pool, user, project, payload(Uuid::new_v4(), version))
            .await
            .is_err()
    );
    assert!(
        enqueue_processing(
            &pool,
            user,
            project,
            payload(Uuid::new_v4(), Uuid::new_v4())
        )
        .await
        .is_err()
    );
    sqlx::query("INSERT INTO studio_reviews(version_id,actor,decision,note) VALUES($1,$2,'approved','Fixture model')")
        .bind(version).bind(user).execute(&pool).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fixture = Fixture {
        base: base.clone(),
        task: Uuid::new_v4(),
        asset: bytes,
        called: Arc::new(AtomicUsize::new(0)),
        unknown: Arc::new(AtomicBool::new(false)),
    };
    let converted_task = Uuid::new_v4();
    let print_task = Uuid::new_v4();
    let unchanged_task = Uuid::new_v4();
    let repaired_task = Uuid::new_v4();
    let converted_stl = geometry::binary_stl_in_mm(
        &geometry::encode_glb(
            &mesh
                .iter()
                .map(|triangle| triangle.map(|point| point.map(|axis| axis * 100.)))
                .collect(),
        )
        .unwrap(),
    )
    .unwrap();
    let delivered = converted_stl.clone();
    let app = Router::new()
        .route("/moderations", post(moderation))
        .route("/responses", post(response))
        .route(
            "/files",
            post(|h: HeaderMap, body: axum::body::Bytes| async move {
                assert!(
                    h["content-type"]
                        .to_str()
                        .unwrap()
                        .starts_with("multipart/form-data;")
                );
                assert!(body.windows(18).any(|w| w == b"approved-model.glb"));
                assert!(body.windows(4).any(|w| w == b"glTF"));
                Json(json!({"code":0,"data":{"file_token":"file_ApprovedModel"}}))
            }),
        )
        .route(
            "/mesh/decimate",
            post(
                |State(f): State<Fixture>, Json(body): Json<Value>| async move {
                    assert_eq!(
                        body,
                        json!({"input":"file_ApprovedModel","model":"v3.0","face_limit":2000,
                "quad":false,"smart_uv":true})
                    );
                    f.called.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"code":0,"data":{"task_id":f.task}}))
                },
            ),
        )
        .route("/models/convert", post(move |Json(body): Json<Value>| async move {
            assert_eq!(body, json!({"input":"file_ApprovedModel","format":"STL","scale_mode":"longest_side","scale_value":0.1}));
            Json(json!({"code":0,"data":{"task_id":converted_task}}))
        }))
        .route("/mesh/print-autofix", post(move |Json(body): Json<Value>| async move {
            let check = body["autofix_3d_printer"].as_bool().unwrap();
            let size = body["max_size_3d_printer"].as_u64().unwrap();
            assert_eq!(body, json!({"input":"file_ApprovedModel","model":"default",
                "autofix_3d_printer":check,"max_size_3d_printer":size}));
            let id = match (check,size) {
                (false,75) => print_task,
                (true,100) => unchanged_task,
                (true,110) => repaired_task,
                _ => panic!("unexpected print request"),
            };
            Json(json!({"code":0,"data":{"task_id":id}}))
        }))
        .route("/tasks/{id}", get(move |State(f): State<Fixture>, Path(id): Path<Uuid>| async move {
            if [print_task, unchanged_task, repaired_task].contains(&id) {
                let mut data = json!({"task_id":id,"status":"success","progress":100,
                    "output":{"printable":{"watertight":true,"non_manifold":0,"thinwall_ratio":0.125}}});
                if id == repaired_task {
                    data["output"]["model_url"] = json!(format!("{}/asset", f.base));
                    data["credits_consumed"] = json!(10);
                    data["cost_amount"] = json!("0.10");
                    data["currency"] = json!("USD");
                }
                Json(json!({"code":0,"data":data}))
            } else if id == converted_task {
                Json(json!({"code":0,"data":{"task_id":id,"status":"success","progress":100,
                    "output":{"model_url":format!("{}/asset?format=stl",f.base)}}}))
            } else {
                result(State(f), Path(id)).await
            }
        }))
        .route("/asset", get(move |State(f): State<Fixture>, uri: axum::http::Uri| async move {
            if uri.query() == Some("format=stl") { delivered } else { f.asset }
        }))
        .merge(processing::routes().with_state(pool.clone()))
        .with_state(fixture.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    provider::MOCK_BASE
        .scope(base.clone(), async {
            let (a, b) = tokio::join!(
                enqueue_processing(&pool, user, project, payload(Uuid::new_v4(), version)),
                enqueue_processing(&pool, user, project, payload(Uuid::new_v4(), version))
            );
            let job = a.unwrap();
            assert_eq!(job, b.unwrap());
            let mut tx = pool.begin().await.unwrap();
            assert_eq!(
                cost::allowance(&mut tx, user).await.unwrap(),
                (initial_free, 2)
            );
            tx.commit().await.unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap())
                .await
                .unwrap();
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1")
                .bind(job)
                .execute(&pool)
                .await
                .unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap())
                .await
                .unwrap();
            let result: (String, String, Uuid, i64) = sqlx::query_as(
                "SELECT j.status,j.credit_state,v.parent_id,
                (SELECT count(*) FROM commerce_promotion_redemptions WHERE studio_job_id=j.id)
             FROM studio_jobs j JOIN studio_versions v ON v.job_id=j.id WHERE j.id=$1",
            )
            .bind(job)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(result, ("review".into(), "spent".into(), version, 1));
            assert_eq!(fixture.called.load(Ordering::SeqCst), 1);

            let uv: processing::Model = serde_json::from_value(json!({
                "version":version,"operation":"smart_uv","bake":false,
            })).unwrap();
            let mut tx = pool.begin().await.unwrap();
            processing::approved(&mut tx, project, &uv).await.unwrap();
            sqlx::query("UPDATE studio_versions SET geometry=jsonb_set(geometry,'{triangles}','80001') WHERE id=$1")
                .bind(version).execute(&mut *tx).await.unwrap();
            let result = processing::approved(&mut tx, project, &uv).await;
            assert!(matches!(result, Err(Error(StatusCode::UNPROCESSABLE_ENTITY, _))));
            tx.rollback().await.unwrap();

            let conversion: processing::Request = serde_json::from_value(json!({
                "id":Uuid::new_v4(),"revision":1,"version":version,"operation":"format_conversion",
                "format":"stl","longest_side_mm":100,"authorized_units":1,"consent":true,
            })).unwrap();
            let job = enqueue_processing(&pool, user, project, conversion).await.unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1")
                .bind(job).execute(&pool).await.unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
            let (new_version, parent, estimate, status): (Uuid, Uuid, String, String) = sqlx::query_as(
                "SELECT v.id,v.parent_id,v.geometry::text,j.status FROM studio_versions v
                 JOIN studio_jobs j ON j.id=v.job_id WHERE j.id=$1",
            ).bind(job).fetch_one(&pool).await.unwrap();
            assert_eq!(parent, version);
            assert_eq!(status, "review");
            let estimate: geometry::Geometry = serde_json::from_str(&estimate).unwrap();
            assert_eq!(estimate.coordinate_units, "mm");
            assert_eq!(estimate.dimensions, [100.; 3]);

            let stranger: Uuid = sqlx::query_scalar("INSERT INTO users(id,email,password_hash,display_name,email_verified_at)
                VALUES(gen_random_uuid(),'other@example.test','unused','Other customer',now()) RETURNING id")
                .fetch_one(&pool).await.unwrap();
            let authorise = |identity: Uuid| {
                let db = pool.clone();
                async move {
                    let token = crate::auth::token();
                    sqlx::query("INSERT INTO sessions(id,user_id,token_hash,csrf_hash,expires_at)
                        VALUES(gen_random_uuid(),$1,$2,$2,now()+interval '1 hour')")
                        .bind(identity).bind(crate::auth::digest(&token)).execute(&db).await.unwrap();
                    format!("ravan_session={token}")
                }
            };
            let customer_cookie = authorise(user).await;
            let other_cookie = authorise(stranger).await;
            let url = format!("{base}/api/studio/projects/{project}/versions/{new_version}/conversion");
            let client = reqwest::Client::new();
            let download = |cookie: &str| client.get(&url).header("cookie", cookie).send();
            assert_eq!(download(&customer_cookie).await.unwrap().status(), StatusCode::NOT_FOUND);
            for decision in ["approved", "rejected"] {
                sqlx::query("INSERT INTO studio_reviews(version_id,actor,decision,note) VALUES($1,$2,$3,'Fixture conversion')")
                    .bind(new_version).bind(user).bind(decision).execute(&pool).await.unwrap();
                let result = download(&customer_cookie).await.unwrap();
                if decision == "approved" {
                    assert_eq!(result.status(), StatusCode::OK);
                    assert_eq!(result.headers()["cache-control"], "private, no-store");
                    assert_eq!(result.headers()["content-disposition"], "attachment; filename=converted.stl");
                    assert_eq!(result.bytes().await.unwrap().as_ref(), converted_stl.as_slice());
                    assert_eq!(download(&other_cookie).await.unwrap().status(), StatusCode::NOT_FOUND);
                } else {
                    assert_eq!(result.status(), StatusCode::NOT_FOUND);
                }
            }
            let print: processing::Request = serde_json::from_value(json!({
                "id":Uuid::new_v4(),"revision":1,"version":version,"operation":"print_check",
                "longest_side_mm":75,"authorized_units":0,"consent":true,
            })).unwrap();
            let active_before: Uuid = sqlx::query_scalar("SELECT active_version FROM studio_projects WHERE id=$1")
                .bind(project).fetch_one(&pool).await.unwrap();
            let mut tx = pool.begin().await.unwrap();
            let credits_before = cost::allowance(&mut tx, user).await.unwrap();
            tx.commit().await.unwrap();
            let job = enqueue_processing(&pool, user, project, print).await.unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1")
                .bind(job).execute(&pool).await.unwrap();
            process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
            let (status, active, released): (String,Uuid,bool) = sqlx::query_as(
                "SELECT j.status,p.active_version,u.status='released' AND j.credit_state='released' FROM studio_jobs j
                 JOIN studio_projects p ON p.id=j.project_id JOIN studio_usage u ON u.id=j.usage_id WHERE j.id=$1",
            ).bind(job).fetch_one(&pool).await.unwrap();
            assert_eq!((status,active,released),("completed".into(),active_before,true));
            let mut tx = pool.begin().await.unwrap();
            assert_eq!(cost::allowance(&mut tx, user).await.unwrap(), credits_before);
            tx.commit().await.unwrap();
            let response = projects::detail(&pool, project, Some(user), false).await.unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), 1024*1024).await.unwrap();
            let result: Value = serde_json::from_slice(&bytes).unwrap();
            let source = result["versions"].as_array().unwrap().iter()
                .find(|candidate|candidate["id"]==json!(version)).unwrap();
            assert_eq!(source["print_checks"][0]["longest_side_mm"],75);
            assert_eq!(source["print_checks"][0]["thinwall_ratio"],0.125);

            for size in [100,110] {
                let repair: processing::Request = serde_json::from_value(json!({
                    "id":Uuid::new_v4(),"revision":1,"version":version,"operation":"print_repair",
                    "longest_side_mm":size,"authorized_units":1,"consent":true,
                })).unwrap();
                let job = enqueue_processing(&pool, user, project, repair).await.unwrap();
                process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
                sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1").bind(job).execute(&pool).await.unwrap();
                process(&pool, &claim(&pool).await.unwrap().unwrap()).await.unwrap();
                let (status, debit, report_version, parent): (String,String,Uuid,Option<Uuid>) = sqlx::query_as(
                    "SELECT j.status,j.credit_state,c.version_id,v.parent_id FROM studio_jobs j
                     JOIN studio_print_checks c ON c.job_id=j.id LEFT JOIN studio_versions v ON v.job_id=j.id
                     WHERE j.id=$1",
                ).bind(job).fetch_one(&pool).await.unwrap();
                let mut tx = pool.begin().await.unwrap();
                let (free,left) = cost::allowance(&mut tx,user).await.unwrap();
                assert_eq!(free, credits_before.0);
                tx.commit().await.unwrap();
                if size==100 {
                    assert_eq!((status.as_str(),debit.as_str(),report_version,parent,left),
                        ("completed","released",version,None,credits_before.1));
                } else {
                    assert_eq!((status.as_str(),debit.as_str(),parent,left),
                        ("review","spent",Some(version),credits_before.1-1));
                    assert_ne!(report_version,version);
                }
            }
        })
        .await;
    server.abort();
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires isolated PostgreSQL and a disposable STUDIO_MASTER_KEY"]
async fn mesh_parts_use_private_input_and_reviewed_upstream_task(pool: PgPool) {
    let (user, project) = provision(&pool).await;
    sqlx::query(
        "INSERT INTO studio_generation_prices(operation,credit_units)
                 VALUES('mesh_segmentation',2),('mesh_completion',3)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason)
                 VALUES(gen_random_uuid(),$1,$1,5,'Mesh parts fixture')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    let (a, b, c, d) = ([0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
    let mesh = vec![[a, c, b], [a, b, d], [a, d, c], [b, c, d]];
    let source_bytes = geometry::encode_glb(&mesh).unwrap();
    let mut glb = gltf::Glb::from_slice(&source_bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    json["nodes"] = json!([{"mesh":0,"name":"tripo_part_0"},{"mesh":0,"name":"tripo_part_1","translation":[2,0,0]}]);
    json["scenes"][0]["nodes"] = json!([0, 1]);
    glb.json = std::borrow::Cow::Owned(serde_json::to_vec(&json).unwrap());
    let segmented_bytes = glb.to_vec().unwrap();

    let mut tx = pool.begin().await.unwrap();
    let p = projects::lock(&mut tx, project, user).await.unwrap();
    let file = Uuid::new_v4();
    files::store(
        &mut tx,
        project,
        file,
        "uploaded",
        files::File {
            name: "Fixture.glb".into(),
            mime: "model/gltf-binary".into(),
            contents: source_bytes.clone(),
        },
    )
    .await
    .unwrap();
    let version = files::version(
        &mut tx,
        &p,
        file,
        None,
        json!({}),
        &geometry::analyse(&mesh, "model units").unwrap(),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO studio_reviews(version_id,actor,decision,note) VALUES($1,$2,'approved','Approved fixture')")
        .bind(version).bind(user).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();

    let queue = |id, version, revision, operation, units| {
        let mut body = json!({"id":id,"version":version,"revision":revision,
            "operation":operation,"authorized_units":units,"consent":true});
        if operation == "mesh_segmentation" {
            body["granularity"] = json!("detailed");
            body["split_by_connectivity"] = json!(true);
        } else {
            body["mode"] = json!("quick_cap");
            body["part_names"] = json!(["tripo_part_1"]);
        }
        serde_json::from_value::<processing::Request>(body).unwrap()
    };
    assert!(
        enqueue_processing(
            &pool,
            user,
            project,
            queue(Uuid::new_v4(), version, 1, "mesh_segmentation", 2)
        )
        .await
        .is_err()
    );
    sqlx::query("UPDATE studio_providers SET mesh_segmentation_enabled=true,mesh_completion_enabled=true WHERE name='tripo'")
        .execute(&pool).await.unwrap();
    assert!(
        enqueue_processing(
            &pool,
            user,
            project,
            queue(Uuid::new_v4(), version, 1, "mesh_completion", 3)
        )
        .await
        .is_err()
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let segment_task = Uuid::new_v4();
    let complete_task = Uuid::new_v4();
    let upload_calls = Arc::new(AtomicUsize::new(0));
    let uploads = upload_calls.clone();
    let polls = Arc::new(AtomicUsize::new(0));
    let asset_base = base.clone();
    let server=Router::new()
        .route("/moderations",post(moderation))
        .route("/responses",post(response))
        .route("/files",post(move |bytes: axum::body::Bytes| {
            let uploads=uploads.clone();
            async move {
                assert!(bytes.windows(b"approved-model.glb".len()).any(|part|part==b"approved-model.glb"));
                uploads.fetch_add(1,Ordering::SeqCst);
                Json(json!({"code":0,"data":{"file_token":"file_ApprovedMesh"}}))
            }
        }))
        .route("/mesh/segment",post(move |Json(body):Json<Value>| async move {
            assert_eq!(body,json!({"input":"file_ApprovedMesh","model":"v2.0-20260430",
                "segmentation_mode":"part","segmentation_granularity":"detailed","split_by_connectivity":true}));
            Json(json!({"code":0,"data":{"task_id":segment_task}}))
        }))
        .route("/mesh/complete",post(move |Json(body):Json<Value>| async move {
            assert_eq!(body,json!({"input":segment_task,"model":"v1.0-20250506","completion_mode":"quick_cap","part_names":["tripo_part_1"]}));
            Json(json!({"code":0,"data":{"task_id":complete_task}}))
        }))
        .route("/tasks/{id}",get(move |Path(id):Path<Uuid>| {
            let asset_base=asset_base.clone();
            let polls=polls.clone();
            async move {
                assert!([segment_task,complete_task].contains(&id));
                let (file,kind)=if id==segment_task{("segmented","mesh_segmentation")}else{("completed","mesh_completion")};
                if id==segment_task {
                    let status=match polls.fetch_add(1,Ordering::SeqCst) {
                        0=>Some(("unexpected",0)),
                        1=>Some(("running",61)),
                        _=>None,
                    };
                    if let Some((status,progress))=status {
                        return Json(json!({"code":0,"data":{"task_id":id,"type":kind,"status":status,"progress":progress}}));
                    }
                }
                Json(json!({"code":0,"data":{"task_id":id,"type":kind,"status":"success","progress":100,
                    "output":{"model_url":format!("{asset_base}/asset?kind={file}")},
                    "credits_consumed":40,"cost_amount":"0.40","currency":"USD"}}))
            }
        }))
        .route("/asset",get(move |uri:axum::http::Uri| {
            let bytes=if uri.query()==Some("kind=segmented"){segmented_bytes.clone()}else{source_bytes.clone()};
            async move {bytes}
        }));
    let server = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    provider::MOCK_BASE.scope(base,async {
        let db=&pool;
        let drive=|id| async move {
            sqlx::query("UPDATE studio_jobs SET next_at=now() WHERE id=$1").bind(id).execute(db).await.unwrap();
            let work=claim(db).await.unwrap().unwrap();
            assert_eq!(work.id,id);
            process(db,&work).await.unwrap();
        };
        let segment=enqueue_processing(&pool,user,project,queue(Uuid::new_v4(),version,1,"mesh_segmentation",2)).await.unwrap();
        assert_eq!(enqueue_processing(&pool,user,project,queue(Uuid::new_v4(),version,1,"mesh_segmentation",2)).await.unwrap(),segment);
        drive(segment).await;
        drive(segment).await;
        assert_eq!(sqlx::query_scalar::<_,i32>("SELECT failures FROM studio_jobs WHERE id=$1")
            .bind(segment).fetch_one(&pool).await.unwrap(),1);
        drive(segment).await;
        assert_eq!(sqlx::query_scalar::<_,i32>("SELECT progress FROM studio_jobs WHERE id=$1")
            .bind(segment).fetch_one(&pool).await.unwrap(),61);
        drive(segment).await;
        let (segmented,segmented_file,revision):(Uuid,Uuid,i64)=sqlx::query_as(
            "SELECT v.id,v.file_id,p.revision FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
             WHERE v.job_id=$1 AND v.parent_id=$2",
        ).bind(segment).bind(version).fetch_one(&pool).await.unwrap();
        assert!(enqueue_processing(&pool,user,project,queue(Uuid::new_v4(),segmented,revision,"mesh_completion",3)).await.is_err());
        sqlx::query("INSERT INTO studio_reviews(version_id,actor,decision,note) VALUES($1,$2,'approved','Approved segmentation')")
            .bind(segmented).bind(user).execute(&pool).await.unwrap();
        sqlx::query("UPDATE studio_jobs SET status='approved',created_at=now()-interval '8 days' WHERE id=$1")
            .bind(segment).execute(&pool).await.unwrap();
        assert!(enqueue_processing(&pool,user,project,queue(Uuid::new_v4(),segmented,revision,"mesh_completion",3)).await.is_err());
        sqlx::query("UPDATE studio_jobs SET created_at=now() WHERE id=$1")
            .bind(segment).execute(&pool).await.unwrap();
        let forged=serde_json::from_value::<processing::Request>(json!({"id":Uuid::new_v4(),
            "version":segmented,"revision":revision,"operation":"mesh_completion","mode":"quick_cap",
            "part_names":["tripo_part_88"],"authorized_units":3,"consent":true})).unwrap();
        assert!(matches!(enqueue_processing(&pool,user,project,forged).await,Err(Error(StatusCode::UNPROCESSABLE_ENTITY,_))));
        let complete=enqueue_processing(&pool,user,project,queue(Uuid::new_v4(),segmented,revision,"mesh_completion",3)).await.unwrap();
        drive(complete).await;
        drive(complete).await;
        let (status,settled,credit,parent,kind):(String,String,String,Uuid,String)=sqlx::query_as(
            "SELECT j.status,u.status,j.credit_state,v.parent_id,f.kind
             FROM studio_jobs j JOIN studio_usage u ON u.id=j.usage_id
             JOIN studio_versions v ON v.job_id=j.id JOIN studio_files f ON f.id=v.file_id WHERE j.id=$1",
        ).bind(complete).fetch_one(&pool).await.unwrap();
        assert_eq!((status.as_str(),settled.as_str(),credit.as_str(),parent,kind.as_str()),
            ("review","accounted","spent",segmented,"generated"));
        assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM studio_files WHERE id=$1)")
            .bind(segmented_file).fetch_one(&pool).await.unwrap());
        let states:Vec<(i32,String)>=sqlx::query_as(
            "SELECT a.credit_units,j.credit_state FROM studio_jobs j
             JOIN studio_job_credit_allocations a ON a.job_id=j.id
             WHERE j.id=ANY($1) ORDER BY a.credit_units",
        ).bind(vec![segment,complete]).fetch_all(&pool).await.unwrap();
        assert_eq!(states,vec![(2,"spent".into()),(3,"spent".into())]);
        assert_eq!(upload_calls.load(Ordering::SeqCst),1);
    }).await;
    server.abort();
}
