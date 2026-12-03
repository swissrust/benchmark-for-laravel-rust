//! Benchmarks and load tests for Laravel for Rust applications.
//!
//! - `laravel bench:run` measures paths of the running application: requests a second,
//!   percentiles, and, with `BENCHMARK_TOKEN`, what a request costs inside: queries, database
//!   time, time on the thread, allocations.
//! - `laravel bench:load` load-tests one path with more and more connections, and tells where
//!   the application stops keeping up.
//! - `laravel bench:code` runs the application's own code, registered with [`bench`].
//! - `--save` and `--compare` keep results under a name and tell what got faster or slower.
//! - AI agents get the same through the application's MCP server, to optimize with numbers.
//!
//! Requests only go to this machine, or to hosts listed in `BENCHMARK_HOSTS`.
//!
//! See the [README](https://github.com/swissrust/benchmark-for-laravel-rust) for the guide.

mod baseline;
mod code;
mod commands;
mod config;
mod cost;
mod load;
mod middleware;
mod provider;
mod report;
mod runner;
mod target;
mod tools;

pub use baseline::{Baseline, Change, Comparison, Moved, Verdict, compare};
pub use code::{bench, benches};
pub use config::BenchmarkConfig;
pub use cost::{Allocator, Statement};
pub use middleware::measure;
pub use provider::BenchmarkServiceProvider;
pub use report::{Inside, Latency, Report};
pub use runner::{LoadTest, Options, load_test, run};

/// Runs the code benchmarks whose names contain `filter`, each for about `seconds`.
///
/// # Errors
///
/// Fails when no benchmark matches, or when one fails.
pub async fn run_code(filter: &str, seconds: u64) -> Result<Vec<Report>, String> {
    let names: Vec<String> = benches()
        .into_iter()
        .filter(|name| name.contains(filter))
        .collect();
    if names.is_empty() {
        return Err(if benches().is_empty() {
            "No code benchmarks are registered. Register one with `benchmark::bench(\"name\", || async { .. })`."
                .to_owned()
        } else {
            format!(
                "No code benchmark's name contains `{filter}`. There are: {}.",
                benches().join(", ")
            )
        });
    }

    let lasting = std::time::Duration::from_secs(seconds.clamp(1, runner::MOST_SECONDS));
    let mut reports = Vec::with_capacity(names.len());
    for name in &names {
        reports.push(code::run(name, lasting).await?);
    }

    Ok(reports)
}

/// Saves results under a name, in the directory of `BENCHMARK_STORAGE`.
///
/// # Errors
///
/// Fails when the name isn't a plain one, or the file can't be written.
pub fn save(name: &str, reports: &[Report]) -> Result<std::path::PathBuf, String> {
    baseline::save(&runner::storage(), name, reports)
}

/// The results saved under a name.
///
/// # Errors
///
/// Fails when nothing is saved under the name.
pub fn saved(name: &str) -> Result<Baseline, String> {
    baseline::load(&runner::storage(), name)
}

/// The names results are saved under.
pub fn saved_names() -> Vec<String> {
    baseline::names(&runner::storage())
}
