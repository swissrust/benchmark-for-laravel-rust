//! Benchmarks of the application's own code: a query, a service, a piece of rendering.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::report::{Report, Samples};

type Work = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>;

static BENCHES: RwLock<BTreeMap<String, Work>> = RwLock::new(BTreeMap::new());

/// How often code runs at least, and at most, whatever the time it is given.
const FEWEST_RUNS: u64 = 5;
const MOST_RUNS: u64 = 2_000_000;

/// Registers a piece of the application's code as a benchmark, which `bench:code` then runs
/// inside the application: with its database, its cache, and its services.
///
/// Register benchmarks where the application registers its services:
///
/// ```no_run
/// benchmark::bench("posts.latest", || async {
///     // Post::query().latest().limit(20).get().await?;
///     Ok::<_, laravel::Error>(())
/// });
/// ```
///
/// The work runs again and again, so it should leave things as it found them. What it returns
/// in `Ok` is dropped; an error stops the benchmark.
pub fn bench<F, Fut, T, E>(name: &str, work: F)
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
    E: Display,
{
    let work: Work = Arc::new(move || {
        let run = work();
        Box::pin(async move { run.await.map(drop).map_err(|error| error.to_string()) })
    });

    BENCHES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(name.to_owned(), work);
}

/// The names of the registered benchmarks.
pub fn benches() -> Vec<String> {
    BENCHES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .keys()
        .cloned()
        .collect()
}

/// Runs one registered benchmark for about as long as it is given.
///
/// # Errors
///
/// Fails when no benchmark has the name, or when its work fails.
pub(crate) async fn run(name: &str, lasting: Duration) -> Result<Report, String> {
    let work = BENCHES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(name)
        .cloned()
        .ok_or_else(|| format!("No benchmark is called `{name}`."))?;
    let failed = |error: String| format!("The benchmark `{name}` failed: {error}");

    // The first run tells what the code sends to the database; it and the next two warm up
    // caches and the connection pool, and aren't counted.
    let (outcome, _, statements) = crate::cost::measure(work(), true).await;
    outcome.map_err(failed)?;
    for _ in 0..2 {
        work().await.map_err(failed)?;
    }

    let mut samples = Samples::default();
    let started = Instant::now();
    let mut runs = 0;
    while runs < FEWEST_RUNS || (started.elapsed() < lasting && runs < MOST_RUNS) {
        let (outcome, cost, _) = crate::cost::measure(work(), false).await;
        outcome.map_err(failed)?;
        samples.ran(cost);
        runs += 1;
    }

    Ok(samples.into_report(&format!("code {name}"), 1, started.elapsed(), statements))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn registered_code_is_run_and_measured() {
        bench("tests.sleep", || async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            Ok::<_, String>(())
        });
        bench("tests.broken", || async { Err::<(), _>("no database") });

        let report = run("tests.sleep", Duration::from_millis(50)).await.unwrap();
        let broken = run("tests.broken", Duration::from_millis(50)).await;
        let missing = run("tests.missing", Duration::from_millis(50)).await;

        assert!(benches().contains(&"tests.sleep".to_owned()));
        assert_eq!(report.name, "code tests.sleep");
        assert!(report.requests >= FEWEST_RUNS);
        assert!(report.latency.p50 >= 1.0);
        assert!(report.inside.is_some());
        assert_eq!(
            broken.unwrap_err(),
            "The benchmark `tests.broken` failed: no database"
        );
        assert!(missing.unwrap_err().contains("tests.missing"));
    }
}
