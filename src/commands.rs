use laravel::Application;
use laravel::console::{Console, command};
use serde_json::json;

use crate::baseline::Comparison;
use crate::config::BenchmarkConfig;
use crate::report::{Report, ms};
use crate::runner::Options;

/// How many routes `bench:run` measures when it picks them itself.
const MOST_ROUTES: usize = 25;

/// Measure paths of the running application
#[command("bench:run")]
#[allow(clippy::too_many_arguments)]
pub async fn run(
    /// The paths to measure, such as `/` or `/posts?page=2`. Without any, the paths of
    /// `BENCHMARK_PATHS`, or every GET route without parameters.
    paths: Vec<String>,
    /// How many connections send requests at once.
    #[arg(long, short)]
    connections: Option<u64>,
    /// How many seconds each path is measured.
    #[arg(long, short)]
    seconds: Option<u64>,
    /// A header to send, as `Name: value`. Repeat it for more.
    #[arg(long = "header", short = 'H', value_name = "HEADER")]
    headers: Vec<String>,
    /// Save the results under this name.
    #[arg(long, value_name = "NAME")]
    save: Option<String>,
    /// Compare the results with the ones saved under this name. Fails when something got slower.
    #[arg(long, value_name = "NAME")]
    compare: Option<String>,
    /// From what change of the median, in percent, a path counts as faster or slower.
    #[arg(long, value_name = "PERCENT", default_value_t = 10.0)]
    threshold: f64,
    /// Print the results as JSON.
    #[arg(long)]
    json: bool,
    app: &Application,
    console: &mut Console,
) -> laravel::Result<u8> {
    let paths = if paths.is_empty() {
        default_paths(app)
    } else {
        paths
    };
    let mut options = Options::configured();
    options.connections = connections.unwrap_or(options.connections);
    options.seconds = seconds.unwrap_or(options.seconds);
    options.headers = headers;

    if !json {
        console.line(format!(
            "Measuring {} path(s) with {} connection(s) for {} second(s) each.",
            paths.len(),
            options.connections,
            options.seconds
        ));
    }

    match crate::run(&paths, &options).await {
        Ok(reports) => finish(reports, save, compare, threshold, json, console),
        Err(error) => Ok(failed(&error, console)),
    }
}

/// Load-test one path with more and more connections
#[command("bench:load")]
#[allow(clippy::too_many_arguments)]
pub async fn load(
    /// The path to test, such as `/posts`.
    path: String,
    /// The numbers of connections to test in turn, separated by commas.
    #[arg(long, value_name = "CONNECTIONS", default_value = "10,25,50,100,200")]
    steps: String,
    /// How many seconds each step runs.
    #[arg(long, short)]
    seconds: Option<u64>,
    /// The method to send. Anything but GET may change data, once for every request.
    #[arg(long, short, default_value = "GET")]
    method: String,
    /// The body to send.
    #[arg(long)]
    body: Option<String>,
    /// A header to send, as `Name: value`. Repeat it for more.
    #[arg(long = "header", short = 'H', value_name = "HEADER")]
    headers: Vec<String>,
    /// Print the results as JSON.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let steps = match crate::tools::steps_of(&steps) {
        Ok(steps) => steps,
        Err(error) => return Ok(failed(&error, console)),
    };
    let mut options = Options::configured();
    options.seconds = seconds.unwrap_or(options.seconds);
    options.method = method;
    options.body = body;
    options.headers = headers;

    let test = match crate::load_test(&path, &steps, &options).await {
        Ok(test) => test,
        Err(error) => return Ok(failed(&error, console)),
    };

    if json {
        console.line(serde_json::to_string_pretty(&test)?);
    } else {
        let rows: Vec<[String; 7]> = test
            .steps
            .iter()
            .map(|step| {
                [
                    step.connections.to_string(),
                    format!("{:.0}", step.per_second),
                    ms(step.latency.p50),
                    ms(step.latency.p95),
                    ms(step.latency.p99),
                    step.failed.to_string(),
                    step.inside.map_or("-".to_owned(), |inside| ms(inside.ms)),
                ]
            })
            .collect();
        console.table(
            [
                "Connections",
                "Req/s",
                "p50",
                "p95",
                "p99",
                "Failed",
                "Inside",
            ],
            rows,
        );
        console.line(&test.summary);
        show_findings(test.steps.last().into_iter(), console);
    }

    Ok(u8::from(test.steps.iter().any(|step| step.failed > 0)))
}

/// Measure the application's code benchmarks
#[command("bench:code")]
pub async fn code(
    /// Only run benchmarks whose name contains this.
    filter: Option<String>,
    /// How many seconds each benchmark runs.
    #[arg(long, short, default_value_t = 2)]
    seconds: u64,
    /// Save the results under this name.
    #[arg(long, value_name = "NAME")]
    save: Option<String>,
    /// Compare the results with the ones saved under this name. Fails when something got slower.
    #[arg(long, value_name = "NAME")]
    compare: Option<String>,
    /// From what change of the median, in percent, a benchmark counts as faster or slower.
    #[arg(long, value_name = "PERCENT", default_value_t = 10.0)]
    threshold: f64,
    /// Print the results as JSON.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    match crate::run_code(filter.as_deref().unwrap_or_default(), seconds).await {
        Ok(reports) => finish(reports, save, compare, threshold, json, console),
        Err(error) => Ok(failed(&error, console)),
    }
}

/// Compare two saved sets of results
#[command("bench:compare")]
pub async fn compare(
    /// The name of the earlier results.
    before: String,
    /// The name of the later results.
    after: String,
    /// From what change of the median, in percent, a benchmark counts as faster or slower.
    #[arg(long, value_name = "PERCENT", default_value_t = 10.0)]
    threshold: f64,
    /// Print the comparison as JSON.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let (before, after) = match (crate::saved(&before), crate::saved(&after)) {
        (Ok(before), Ok(after)) => (before, after),
        (Err(error), _) | (_, Err(error)) => return Ok(failed(&error, console)),
    };
    let comparison = crate::compare(&before.reports, &after.reports, threshold);

    if json {
        console.line(serde_json::to_string_pretty(&comparison)?);
    } else {
        show_comparison(&comparison, console);
    }

    Ok(u8::from(comparison.regressed))
}

/// Every GET route that needs nothing filled in, which is what can be measured unasked.
fn default_paths(app: &Application) -> Vec<String> {
    let configured = app
        .config()
        .section::<BenchmarkConfig>()
        .paths
        .clone()
        .unwrap_or_default();
    let mut paths: Vec<String> = configured
        .split(',')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();

    if paths.is_empty() {
        paths = app
            .routes()
            .iter()
            .filter(|route| {
                route.domain.is_none() && route.methods.iter().any(|method| method == "GET")
            })
            .map(|route| route.uri.clone())
            .filter(|uri| {
                uri.starts_with('/') && !uri.contains(['{', '*', ':']) && !uri.starts_with("/_")
            })
            .collect();
        paths.sort();
        paths.dedup();
        paths.truncate(MOST_ROUTES);
    }

    paths
}

fn failed(error: &str, console: &mut Console) -> u8 {
    console.error(error);
    2
}

/// Shows the results, saves and compares them as asked, and tells with the exit code whether
/// something got slower.
fn finish(
    reports: Vec<Report>,
    save: Option<String>,
    compare: Option<String>,
    threshold: f64,
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let comparison = match compare.as_deref().map(crate::saved) {
        Some(Ok(before)) => Some(crate::compare(&before.reports, &reports, threshold)),
        Some(Err(error)) => return Ok(failed(&error, console)),
        None => None,
    };
    let saved_to = match save.as_deref().map(|name| crate::save(name, &reports)) {
        Some(Ok(file)) => Some(file),
        Some(Err(error)) => return Ok(failed(&error, console)),
        None => None,
    };
    let regressed = comparison
        .as_ref()
        .is_some_and(|comparison| comparison.regressed);

    if json {
        console.line(serde_json::to_string_pretty(&json!({
            "reports": reports,
            "comparison": comparison,
            "saved_as": save,
        }))?);
        return Ok(u8::from(regressed));
    }

    let rows: Vec<[String; 9]> = reports
        .iter()
        .map(|report| {
            let inside = report.inside;
            [
                report.name.clone(),
                format!("{:.0}", report.per_second),
                ms(report.latency.p50),
                ms(report.latency.p95),
                ms(report.latency.p99),
                inside.map_or("-".to_owned(), |inside| format!("{:.1}", inside.queries)),
                inside.map_or("-".to_owned(), |inside| ms(inside.database_ms)),
                inside
                    .and_then(|inside| inside.allocations)
                    .map_or("-".to_owned(), |allocations| format!("{allocations:.0}")),
                report.failed.to_string(),
            ]
        })
        .collect();
    console.table(
        [
            "Measured",
            "Per second",
            "p50",
            "p95",
            "p99",
            "Queries",
            "Database",
            "Allocations",
            "Failed",
        ],
        rows,
    );
    show_findings(reports.iter(), console);

    if reports.iter().all(|report| report.inside.is_none()) {
        console.line(
            "Set BENCHMARK_TOKEN (32 characters or more) and restart the application to see queries, database time, and allocations.",
        );
        if cfg!(debug_assertions) {
            console.line("This is a debug build. If the application is one too, measure a release build: debug builds are many times slower.");
        }
    }
    if let Some(comparison) = &comparison {
        show_comparison(comparison, console);
    }
    if let (Some(name), Some(file)) = (&save, &saved_to) {
        console.line(format!("Saved as `{name}` ({}).", file.display()));
    }

    Ok(u8::from(regressed))
}

fn show_findings<'a>(reports: impl Iterator<Item = &'a Report>, console: &mut Console) {
    for report in reports {
        for finding in &report.findings {
            console.line(format!("! {}: {finding}", report.name));
        }
    }
}

fn show_comparison(comparison: &Comparison, console: &mut Console) {
    let moved = |moved: Option<crate::Moved>| {
        moved.map_or("-".to_owned(), |moved| {
            format!(
                "{} -> {} ({:+.1}%)",
                ms(moved.before),
                ms(moved.after),
                moved.percent
            )
        })
    };
    let rows: Vec<[String; 4]> = comparison
        .changes
        .iter()
        .map(|change| {
            [
                change.name.clone(),
                moved(change.p50),
                moved(change.p95),
                change.verdict.as_str().to_owned(),
            ]
        })
        .collect();

    console.table(["Compared", "p50", "p95", ""], rows);
    for change in &comparison.changes {
        for note in &change.notes {
            console.line(format!("! {}: {note}", change.name));
        }
    }
    if comparison.regressed {
        console.error(&comparison.summary);
    } else {
        console.success(&comparison.summary);
    }
}
