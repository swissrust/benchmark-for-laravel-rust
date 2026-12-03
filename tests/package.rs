use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use benchmark::BenchmarkServiceProvider;
use laravel::config::database::{ConnectionConfig, Database};
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::http::Response;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

async fn repeated() -> laravel::Result<&'static str> {
    for _ in 0..6 {
        db::query!("SELECT CAST(1 AS BIGINT)")
            .scalar::<i64>()
            .await?;
    }
    Ok("repeated")
}

async fn broken() -> laravel::Result<&'static str> {
    Err(laravel::Error::msg("broken on purpose"))
}

fn configure(envs: Vec<(&'static str, &'static str)>) -> ApplicationBuilder {
    static APPLICATIONS: AtomicUsize = AtomicUsize::new(0);
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "application-{}-{}",
        std::process::id(),
        APPLICATIONS.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("a directory");
    let storage: &'static str = base.join("benchmark").to_string_lossy().into_owned().leak();

    let mut all = vec![
        ("APP_DEBUG", "true"),
        ("DB_CONNECTION", "sqlite"),
        ("BENCHMARK_TOKEN", TOKEN),
        ("BENCHMARK_STORAGE", storage),
    ];
    all.extend(envs);

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(all)
        .with_config(|config, _| {
            config.section_mut::<Database>().add_connection(
                "sqlite",
                ConnectionConfig::new("sqlite::memory:".to_owned()),
            );
        })
        .with_providers(|providers| {
            providers.add(BenchmarkServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/fast", async || "fast");
                route.get("/repeated", repeated);
                route.get("/moved", async || {
                    Response::new("")
                        .with_status(302)
                        .with_header("location", "/fast")
                });
                route.get("/posts/{post}", async || "a post");
            });
            routing.api(|route| {
                route.get("/broken", broken);
            });
        })
}

/// The address of an application that really listens, on its own thread, for the whole test run.
fn served() -> &'static str {
    static ADDRESS: OnceLock<&'static str> = OnceLock::new();

    ADDRESS.get_or_init(|| {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a port")
            .port();
        let address: &'static str = format!("http://127.0.0.1:{port}").leak();

        std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("a runtime")
                .block_on(async move {
                    let app = configure(Vec::new()).create();
                    app.serve(("127.0.0.1", port)).await.expect("a server");
                });
        });
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        address
    })
}

fn create() -> Application {
    configure(vec![("BENCHMARK_URL", served())]).create()
}

fn pointed_elsewhere() -> Application {
    configure(vec![("BENCHMARK_URL", "http://192.0.2.10:8000")]).create()
}

fn pointed_at_nothing() -> Application {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a port")
        .port();

    configure(vec![(
        "BENCHMARK_URL",
        format!("http://127.0.0.1:{port}").leak(),
    )])
    .create()
}

#[laravel::test(app = create)]
async fn a_request_with_the_token_is_told_what_it_cost(app: Application) {
    let measured = app.get("/repeated").header("x-benchmark", TOKEN).await;
    let detailed = app
        .get("/repeated")
        .header("x-benchmark", TOKEN)
        .header("x-benchmark-detail", "1")
        .await;

    measured.assert_ok();
    let cost = measured.header("x-benchmark-server").expect("the cost");
    assert!(cost.contains("queries=6"), "{cost}");
    assert!(cost.contains("took="), "{cost}");
    assert!(measured.header("x-benchmark-queries").is_none());

    let statements: Value = serde_json::from_str(
        detailed
            .header("x-benchmark-queries")
            .expect("the statements"),
    )
    .unwrap();
    assert_eq!(statements[0]["times"], 6);
    assert_eq!(statements[0]["sql"], "SELECT CAST(1 AS BIGINT)");
    assert!(
        statements[0]["location"]
            .as_str()
            .unwrap()
            .contains("tests/package.rs")
    );
}

#[laravel::test(app = create)]
async fn a_request_without_the_token_is_told_nothing(app: Application) {
    let plain = app.get("/repeated").await;
    let guessed = app
        .get("/repeated")
        .header("x-benchmark", "0123456789abcdef0123456789abcdeX")
        .header("x-benchmark-detail", "1")
        .await;

    plain.assert_ok();
    assert!(plain.header("x-benchmark-server").is_none());
    guessed.assert_ok();
    assert!(guessed.header("x-benchmark-server").is_none());
    assert!(guessed.header("x-benchmark-queries").is_none());
}

#[laravel::test(app = create)]
async fn paths_are_measured_saved_and_compared(app: Application) {
    let first = app
        .command("bench:run /fast /repeated --seconds 1 --connections 2 --save before")
        .await;
    first.assert_successful();
    first.assert_output_contains("GET /fast");
    first.assert_output_contains("GET /repeated");
    first.assert_output_contains("ran the same statement 6 times");
    first.assert_output_contains("Saved as `before`");

    let second = app
        .command("bench:run /fast /repeated --seconds 1 --connections 2 --compare before --threshold 100000 --json")
        .await;
    second.assert_successful();
    let told: Value = serde_json::from_str(second.output()).unwrap();
    assert_eq!(told["reports"][1]["inside"]["queries"], 6.0);
    assert!(told["reports"][0]["requests"].as_u64().unwrap() > 10);
    assert_eq!(told["comparison"]["regressed"], false);
    assert_eq!(told["comparison"]["changes"][0]["verdict"], "same");

    let compared = app.command("bench:compare before before").await;
    compared.assert_successful();
    compared.assert_output_contains("GET /repeated");
    compared.assert_error_output_contains("0 faster, 0 slower, 2 unchanged");

    app.command("bench:compare before missing")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("Saved are: before");
}

#[laravel::test(app = create)]
async fn without_paths_the_routes_without_parameters_are_measured(app: Application) {
    let shown = app.command("bench:run --seconds 1 --connections 1").await;

    shown.assert_output_contains("GET /fast");
    shown.assert_output_contains("GET /api/broken");
    shown.assert_output_contains("5xx");
    shown.assert_output_contains("GET /moved: Every answer was a redirect");
    assert!(!shown.output().contains("posts"));
}

#[laravel::test(app = create)]
async fn a_load_test_steps_through_the_connections(app: Application) {
    let shown = app
        .command("bench:load /fast --steps 1,4 --seconds 1")
        .await;

    shown.assert_successful();
    shown.assert_output_contains("Connections");
    shown.assert_output_contains("GET /fast peaks at");

    app.command("bench:load /fast --steps 1,many")
        .await
        .assert_exit_code(2);
    app.command("bench:load //example.com/ --steps 1")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("leads away from the application");
}

#[laravel::test(app = pointed_elsewhere)]
async fn another_machine_is_never_tested(app: Application) {
    app.command("bench:run /")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("BENCHMARK_HOSTS");

    let told = mcp::testing::tool("benchmark_load", json!({ "path": "/" })).await;
    told.assert_has_errors().assert_see("BENCHMARK_HOSTS");
}

#[laravel::test(app = pointed_at_nothing)]
async fn an_application_that_is_not_running_is_said_so(app: Application) {
    app.command("bench:run /")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("doesn't answer");
}

#[laravel::test(app = create)]
async fn code_is_measured_inside_the_application(app: Application) {
    benchmark::bench("tests.query", || async {
        db::query!("SELECT CAST(2 AS BIGINT)").scalar::<i64>().await
    });

    let shown = app
        .command("bench:code tests.query --seconds 1 --json")
        .await;
    shown.assert_successful();
    let told: Value = serde_json::from_str(shown.output()).unwrap();
    assert_eq!(told["reports"][0]["name"], "code tests.query");
    assert_eq!(told["reports"][0]["inside"]["queries"], 1.0);
    assert_eq!(
        told["reports"][0]["statements"][0]["sql"],
        "SELECT CAST(2 AS BIGINT)"
    );

    app.command("bench:code nothing.like.this")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("tests.query");
}

#[laravel::test(app = create)]
async fn agents_measure_save_and_compare(_app: Application) {
    let first = mcp::testing::tool(
        "benchmark_run",
        json!({ "paths": "/fast, /repeated", "seconds": 1, "connections": 2, "save_as": "agent-before" }),
    )
    .await;
    let reports = &first.assert_ok().structured()["reports"];
    assert_eq!(reports[0]["name"], "GET /fast");
    assert_eq!(reports[1]["inside"]["queries"], 6.0);
    assert!(reports[1]["findings"][0].as_str().unwrap().contains("N+1"));
    assert_eq!(first.structured()["saved_as"], "agent-before");

    let listed = mcp::testing::tool("benchmark_compare", json!({})).await;
    assert_eq!(
        listed.assert_ok().structured()["saved"],
        json!(["agent-before"])
    );

    let compared = mcp::testing::tool(
        "benchmark_compare",
        json!({ "before": "agent-before", "after": "agent-before" }),
    )
    .await;
    assert_eq!(
        compared.assert_ok().structured()["comparison"]["regressed"],
        false
    );

    let load = mcp::testing::tool(
        "benchmark_load",
        json!({ "path": "/fast", "steps": "1,2", "seconds": 1 }),
    )
    .await;
    assert_eq!(
        load.assert_ok().structured()["load_test"]["steps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    mcp::testing::tool(
        "benchmark_run",
        json!({ "paths": "/fast,/repeated", "seconds": 30 }),
    )
    .await
    .assert_has_errors()
    .assert_see("40 seconds");
    mcp::testing::tool(
        "benchmark_run",
        json!({ "paths": "/fast", "connections": 500 }),
    )
    .await
    .assert_has_errors();
    mcp::testing::tool(
        "benchmark_run",
        json!({ "paths": "/fast", "headers": "Host: example.com" }),
    )
    .await
    .assert_has_errors()
    .assert_see("can't be set");
    mcp::testing::tool(
        "benchmark_run",
        json!({ "paths": "/fast", "save_as": "../outside", "seconds": 1 }),
    )
    .await
    .assert_has_errors();
}
