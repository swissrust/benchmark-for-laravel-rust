use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

use crate::config::{BenchmarkConfig, SHORTEST_TOKEN};

/// Registers the benchmark's commands and its tools for agents, and, with `BENCHMARK_TOKEN`
/// set, the middleware that tells the benchmark what a request cost inside the application.
///
/// ```no_run
/// use laravel::Application;
///
/// Application::configure().with_providers(|providers| {
///     providers.add(benchmark::BenchmarkServiceProvider);
/// });
/// ```
pub struct BenchmarkServiceProvider;

impl ServiceProvider for BenchmarkServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));

        let config = app.config().section::<BenchmarkConfig>().clone();
        let offers_tools = config.agent_tools.unwrap_or(app.config().app.debug);

        crate::tools::register(offers_tools);
        mcp::skill("benchmark", include_str!("../skills/benchmark/SKILL.md"));

        if config.usable_token().is_some() {
            app.middleware()
                .web(|web| {
                    web.prepend(crate::middleware::measure);
                })
                .api(|api| {
                    api.prepend(crate::middleware::measure);
                });
        } else if config
            .token
            .as_deref()
            .is_some_and(|token| !token.trim().is_empty())
        {
            tracing::warn!(
                target: "benchmark",
                "BENCHMARK_TOKEN is shorter than {SHORTEST_TOKEN} characters and is ignored: the application won't tell what requests cost inside."
            );
        }
    }

    #[cfg(feature = "database")]
    async fn boot(&self, _app: &laravel::container::Container) -> laravel::Result<()> {
        laravel::db::listen(crate::cost::record_query);

        Ok(())
    }
}
