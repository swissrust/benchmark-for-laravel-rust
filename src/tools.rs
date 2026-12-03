//! What AI agents can do with the benchmark, through the application's MCP server: measure,
//! change the code, and measure again.

use mcp::Tool;
use serde_json::{Value, json};

use crate::report::Report;
use crate::runner::Options;

/// How much one call may ask for, so that it answers within the server's time limit and an
/// agent can't keep the application under load for long.
const MOST_CONNECTIONS: u64 = 200;
const MOST_SECONDS_A_CALL: u64 = 40;

pub(crate) fn register(offered: bool) {
    mcp::register(
        Tool::new(
            "benchmark_run",
            "Measures paths of the running application under load: requests a second, latency percentiles, and \
             (when BENCHMARK_TOKEN is set) what one request costs inside: queries, database time, time on the \
             thread, allocations, and the statements it repeats. Each report has `findings` that say what to fix. \
             Use it before and after a change: save the first run with `save_as`, and pass that name as \
             `compare_with` afterwards to see what got faster or slower. Only sends GET requests.",
        )
        .optional_text(
            "paths",
            "The paths to measure, separated by commas, such as `/,/posts?page=2`. Without them, the paths of BENCHMARK_PATHS.",
        )
        .optional_integer("connections", "How many connections send requests at once (1 to 200). By default, BENCHMARK_CONNECTIONS.")
        .optional_integer("seconds", "How many seconds each path is measured. By default 3. Paths times seconds may be 40 at most.")
        .optional_text("headers", "Headers to send, one a line, each as `Name: value`: a session cookie or a token for pages behind a login.")
        .optional_text("save_as", "A name to save the results under, such as `before`.")
        .optional_text("compare_with", "The name of saved results to compare these with.")
        .closed_world()
        .when(move || offered)
        .requires("benchmark.run")
        .limit(6, std::time::Duration::from_secs(60))
        .handle(|arguments| async move {
            let config = crate::runner::config();
            let given = arguments["paths"].as_str().or(config.paths.as_deref()).unwrap_or_default();
            let paths: Vec<String> = given
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect();
            if paths.is_empty() {
                return Err("Name the paths to measure in `paths`, such as `/`.".to_owned());
            }
            let options = options(&arguments, paths.len() as u64)?;

            let reports = crate::run(&paths, &options).await?;

            finished(reports, &arguments)
        }),
    );

    mcp::register(
        Tool::new(
            "benchmark_load",
            "Load-tests one path of the running application: measures it with more and more connections, and tells \
             at how many the application stops keeping up, where requests start to fail, and how latency grows. \
             Only sends GET requests.",
        )
        .text("path", "The path to test, such as `/posts`.")
        .optional_text("steps", "The numbers of connections to test in turn, separated by commas (each 1 to 200). By default `10,50,100`.")
        .optional_integer("seconds", "How many seconds each step runs. By default 3. Steps times seconds may be 40 at most.")
        .optional_text("headers", "Headers to send, one a line, each as `Name: value`.")
        .closed_world()
        .when(move || offered)
        .requires("benchmark.run")
        .limit(6, std::time::Duration::from_secs(60))
        .handle(|arguments| async move {
            let steps = steps_of(arguments["steps"].as_str().unwrap_or("10,50,100"))?;
            if steps.iter().any(|step| *step > MOST_CONNECTIONS) {
                return Err(format!("A step may have {MOST_CONNECTIONS} connections at most."));
            }
            let options = options(&arguments, steps.len() as u64)?;

            let test = crate::load_test(arguments["path"].as_str().unwrap_or_default(), &steps, &options).await?;

            Ok(json!({ "load_test": test }))
        }),
    );

    mcp::register(
        Tool::new(
            "benchmark_code",
            "Runs the application's code benchmarks (registered with `benchmark::bench`) inside the application, and \
             reports how long one run takes, its queries, database time, and allocations. Use it to compare two ways \
             of writing a query or a function: save the first run with `save_as`, change the code, and compare.",
        )
        .optional_text("filter", "Only run benchmarks whose name contains this. Without it, all of them.")
        .optional_integer("seconds", "How many seconds each benchmark runs. By default 2. Benchmarks times seconds may be 40 at most.")
        .optional_text("save_as", "A name to save the results under.")
        .optional_text("compare_with", "The name of saved results to compare these with.")
        .closed_world()
        .when(move || offered)
        .requires("benchmark.run")
        .limit(6, std::time::Duration::from_secs(60))
        .handle(|arguments| async move {
            let filter = arguments["filter"].as_str().unwrap_or_default();
            let seconds = arguments["seconds"].as_u64().unwrap_or(2).max(1);
            let matching = crate::benches().iter().filter(|name| name.contains(filter)).count() as u64;
            if matching * seconds > MOST_SECONDS_A_CALL {
                return Err(format!(
                    "{matching} benchmarks for {seconds} seconds each take longer than a call may ({MOST_SECONDS_A_CALL} seconds): narrow the filter or lower the seconds."
                ));
            }

            let reports = crate::run_code(filter, seconds).await?;

            finished(reports, &arguments)
        }),
    );

    mcp::register(
        Tool::new(
            "benchmark_compare",
            "Compares two saved sets of benchmark results, and tells what got faster, slower, or stayed the same. \
             Without names, lists what is saved.",
        )
        .optional_text("before", "The name of the earlier results.")
        .optional_text("after", "The name of the later results.")
        .optional_number("threshold", "From what change of the median, in percent, a benchmark counts as faster or slower. By default 10.")
        .closed_world()
        .idempotent()
        .when(move || offered)
        .requires("benchmark.read")
        .handle(|arguments| async move {
            let (Some(before), Some(after)) = (arguments["before"].as_str(), arguments["after"].as_str()) else {
                return Ok(json!({ "saved": crate::saved_names() }));
            };
            let (before, after) = (crate::saved(before)?, crate::saved(after)?);
            let threshold = arguments["threshold"].as_f64().unwrap_or(10.0);

            Ok(json!({ "comparison": crate::compare(&before.reports, &after.reports, threshold) }))
        }),
    );
}

/// The options an agent asked for, within what one call may take.
fn options(arguments: &Value, measurements: u64) -> Result<Options, String> {
    let mut options = Options::configured();
    options.connections = arguments["connections"]
        .as_u64()
        .unwrap_or(options.connections.min(MOST_CONNECTIONS));
    options.seconds = arguments["seconds"].as_u64().unwrap_or(3);
    options.headers = arguments["headers"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();

    if !(1..=MOST_CONNECTIONS).contains(&options.connections) {
        return Err(format!("Connections go from 1 to {MOST_CONNECTIONS}."));
    }
    if options.seconds == 0 || measurements * options.seconds > MOST_SECONDS_A_CALL {
        return Err(format!(
            "{measurements} measurements of {} seconds each take longer than a call may ({MOST_SECONDS_A_CALL} seconds): measure less at once, or for fewer seconds.",
            options.seconds
        ));
    }

    Ok(options)
}

pub(crate) fn steps_of(given: &str) -> Result<Vec<u64>, String> {
    given
        .split(',')
        .map(str::trim)
        .filter(|step| !step.is_empty())
        .map(|step| {
            step.parse()
                .map_err(|_| format!("`{step}` isn't a number of connections."))
        })
        .collect()
}

/// Saves and compares as asked, and answers with everything an agent needs to go on.
fn finished(reports: Vec<Report>, arguments: &Value) -> Result<Value, String> {
    let mut answer = json!({});

    if let Some(name) = arguments["compare_with"].as_str() {
        let before = crate::saved(name)?;
        answer["comparison"] = json!(crate::compare(&before.reports, &reports, 10.0));
    }
    if let Some(name) = arguments["save_as"].as_str() {
        crate::save(name, &reports)?;
        answer["saved_as"] = json!(name);
    }
    if reports.iter().all(|report| report.inside.is_none()) {
        answer["note"] = json!(
            "The application didn't tell what requests cost inside. Set BENCHMARK_TOKEN (32 characters or more) in its environment and restart it to see queries, database time, and allocations."
        );
    }
    answer["reports"] = json!(reports);

    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_from_a_list() {
        assert_eq!(steps_of("10, 50,100").unwrap(), [10, 50, 100]);
        assert!(steps_of("10,many").is_err());
    }
}
