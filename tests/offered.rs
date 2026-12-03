use benchmark::BenchmarkServiceProvider;
use laravel::testing::prelude::*;

fn configured(envs: Vec<(&'static str, &'static str)>) -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs)
        .with_providers(|providers| {
            providers.add(BenchmarkServiceProvider);
        })
        .create()
}

fn is_offered(name: &str) -> bool {
    mcp::tools()
        .iter()
        .find(|tool| tool.name() == name)
        .is_some_and(mcp::Tool::is_offered)
}

/// One test, because tools are registered for the whole process.
#[test]
fn agents_only_get_the_tools_while_debugging_or_when_allowed() {
    let _production = configured(vec![("APP_DEBUG", "false")]);
    assert!(!is_offered("benchmark_run"));
    assert!(!is_offered("benchmark_load"));
    assert!(!is_offered("benchmark_code"));
    assert!(!is_offered("benchmark_compare"));

    let _debugging = configured(vec![("APP_DEBUG", "true")]);
    assert!(is_offered("benchmark_run"));

    let _refused = configured(vec![
        ("APP_DEBUG", "true"),
        ("BENCHMARK_AGENT_TOOLS", "false"),
    ]);
    assert!(!is_offered("benchmark_load"));

    let _allowed = configured(vec![
        ("APP_DEBUG", "false"),
        ("BENCHMARK_AGENT_TOOLS", "true"),
    ]);
    assert!(is_offered("benchmark_load"));
}
