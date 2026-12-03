use laravel::config::Section;

/// The shortest token that unlocks the server's own figures.
pub(crate) const SHORTEST_TOKEN: usize = 32;

/// The benchmark's configuration, read from the `BENCHMARK_*` environment variables.
#[derive(Debug, Clone, Section)]
pub struct BenchmarkConfig {
    /// Where the running application answers, such as `http://127.0.0.1:8000`. Unset, the
    /// address the server listens on (`SERVER_HOST` and `SERVER_PORT`).
    #[env("BENCHMARK_URL")]
    pub url: Option<String>,
    /// Hosts that may be tested besides this machine, separated by commas, such as
    /// `staging.example.com`. Only list hosts that are yours.
    #[env("BENCHMARK_HOSTS")]
    pub hosts: Option<String>,
    /// A secret of at least 32 characters. With it, the application tells the benchmark what
    /// each request cost inside: queries, database time, time on the thread, and allocations.
    #[env("BENCHMARK_TOKEN")]
    pub token: Option<String>,
    /// The paths `bench:run` measures when it is given none, separated by commas. Unset, every
    /// `GET` route without parameters.
    #[env("BENCHMARK_PATHS")]
    pub paths: Option<String>,
    /// How many connections send requests at once.
    #[env("BENCHMARK_CONNECTIONS", default = 8)]
    pub connections: u64,
    /// How many seconds each path is measured.
    #[env("BENCHMARK_SECONDS", default = 5)]
    pub seconds: u64,
    /// The directory saved results are kept in. A relative path starts at the application's
    /// directory.
    #[env("BENCHMARK_STORAGE", default = "storage/benchmark".to_owned())]
    pub storage: String,
    /// Whether AI agents may run benchmarks and load tests through the application's MCP
    /// server. Unset, they may while `APP_DEBUG` is on.
    #[env("BENCHMARK_AGENT_TOOLS")]
    pub agent_tools: Option<bool>,
}

impl BenchmarkConfig {
    /// The token, when it is long enough to be one.
    pub(crate) fn usable_token(&self) -> Option<&str> {
        self.token
            .as_deref()
            .map(str::trim)
            .filter(|token| token.len() >= SHORTEST_TOKEN)
    }
}
