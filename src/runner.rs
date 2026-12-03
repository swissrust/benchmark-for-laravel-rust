//! Runs benchmarks and load tests against the application the configuration names.

use std::path::PathBuf;
use std::time::Duration;

use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::config::BenchmarkConfig;
use crate::load::Plan;
use crate::report::Report;
use crate::target::Target;

/// The most a single measurement may ask for.
pub(crate) const MOST_CONNECTIONS: u64 = 1000;
pub(crate) const MOST_SECONDS: u64 = 300;

/// How to send the requests of a benchmark or a load test.
#[derive(Debug, Clone)]
pub struct Options {
    /// How many connections send requests at once.
    pub connections: u64,
    /// How many seconds each path, or each step of a load test, is measured.
    pub seconds: u64,
    /// The method, such as `GET`.
    pub method: String,
    /// Headers to send, each as `Name: value`.
    pub headers: Vec<String>,
    /// The body to send.
    pub body: Option<String>,
}

/// What a load test found: one report for each number of connections, and where the
/// application stopped keeping up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadTest {
    pub name: String,
    pub steps: Vec<Report>,
    /// The number of connections with the most requests a second.
    pub best_connections: u64,
    /// The most requests a second any step reached.
    pub most_per_second: f64,
    /// The load test in a few sentences.
    pub summary: String,
}

pub(crate) fn config() -> BenchmarkConfig {
    laravel::config::config()
        .section::<BenchmarkConfig>()
        .clone()
}

/// The directory saved results are kept in.
pub(crate) fn storage() -> PathBuf {
    let app = laravel::config::config();

    app.app
        .base_path
        .join(&app.section::<BenchmarkConfig>().storage)
}

impl Options {
    /// The configured connections and seconds, a `GET`, and nothing else.
    pub fn configured() -> Self {
        let config = config();

        Self {
            connections: config.connections,
            seconds: config.seconds,
            method: "GET".to_owned(),
            headers: Vec::new(),
            body: None,
        }
    }

    async fn plans(&self, paths: &[String]) -> Result<(reqwest::Client, Vec<Plan>), String> {
        let app = laravel::config::config();
        let config = app.section::<BenchmarkConfig>();
        let target = Target::of(config, (&app.server.host, app.server.port)).await?;

        if !(1..=MOST_CONNECTIONS).contains(&self.connections) {
            return Err(format!("Connections go from 1 to {MOST_CONNECTIONS}."));
        }
        if !(1..=MOST_SECONDS).contains(&self.seconds) {
            return Err(format!("Seconds go from 1 to {MOST_SECONDS}."));
        }
        let method = Method::from_bytes(self.method.trim().to_ascii_uppercase().as_bytes())
            .map_err(|_| format!("`{}` isn't an HTTP method.", self.method))?;
        let headers = crate::load::headers_of(self.headers.iter().map(String::as_str))?;

        let plans = paths
            .iter()
            .map(|path| {
                Ok(Plan {
                    method: method.clone(),
                    url: target.url(path.trim())?,
                    headers: headers.clone(),
                    body: self.body.clone(),
                    connections: self.connections as usize,
                    lasting: Duration::from_secs(self.seconds),
                    token: config.usable_token().map(str::to_owned),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let client = target.client(MOST_CONNECTIONS as usize)?;

        Ok((client, plans))
    }
}

/// Measures each path of the running application, one after the other.
///
/// # Errors
///
/// Fails when the target isn't one that may be tested, a path or an option is malformed, or
/// the application doesn't answer.
pub async fn run(paths: &[String], options: &Options) -> Result<Vec<Report>, String> {
    if paths.is_empty() {
        return Err("There is nothing to measure: name a path, such as `/`.".to_owned());
    }
    let (client, plans) = options.plans(paths).await?;

    let mut reports = Vec::with_capacity(plans.len());
    for plan in &plans {
        reports.push(crate::load::run(&client, plan).await?);
    }

    Ok(reports)
}

/// Load-tests one path: measures it with each number of connections in turn, and tells where
/// the application stops keeping up.
///
/// # Errors
///
/// Fails for the reasons [`run`] does, or when a step is out of range.
pub async fn load_test(path: &str, steps: &[u64], options: &Options) -> Result<LoadTest, String> {
    if steps.is_empty()
        || steps
            .iter()
            .any(|step| !(1..=MOST_CONNECTIONS).contains(step))
    {
        return Err(format!(
            "Steps are numbers of connections from 1 to {MOST_CONNECTIONS}, such as 10,50,100."
        ));
    }
    let (client, plans) = options.plans(&[path.to_owned()]).await?;
    let plan = &plans[0];

    let mut reports = Vec::with_capacity(steps.len());
    for step in steps {
        let step = Plan {
            connections: *step as usize,
            ..plan.clone()
        };
        reports.push(crate::load::run(&client, &step).await?);
    }

    Ok(summarized(plan.name(), reports))
}

fn summarized(name: String, steps: Vec<Report>) -> LoadTest {
    let best = steps
        .iter()
        .max_by(|a, b| a.per_second.total_cmp(&b.per_second))
        .cloned();
    let (best_connections, most_per_second) = best
        .as_ref()
        .map_or((0, 0.0), |best| (best.connections, best.per_second));

    let mut summary = format!(
        "{name} peaks at {most_per_second:.0} requests a second with {best_connections} connections."
    );
    if let Some(first) = steps.iter().find(|step| step.failed > 0) {
        summary.push_str(&format!(
            " From {} connections on, requests fail ({} of {}).",
            first.connections,
            first.failed,
            first.requests + first.statuses.get("failed").copied().unwrap_or(0)
        ));
    }
    if let (Some(best), Some(last)) = (&best, steps.last())
        && last.connections > best.connections
    {
        summary.push_str(&format!(
            " Beyond that, more connections only wait longer: the 95th percentile goes from {} to {} at {} connections.",
            crate::report::ms(best.latency.p95),
            crate::report::ms(last.latency.p95),
            last.connections
        ));
    } else if steps.len() > 1 {
        summary.push_str(" Throughput was still growing at the last step: try more connections to find the limit.");
    }

    LoadTest {
        name,
        steps,
        best_connections,
        most_per_second,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::report::Latency;

    fn step(connections: u64, per_second: f64, p95: f64, failed: u64) -> Report {
        Report {
            name: "GET /".to_owned(),
            connections,
            seconds: 5.0,
            requests: 1000,
            per_second,
            latency: Latency {
                p95,
                ..Latency::default()
            },
            statuses: BTreeMap::new(),
            failed,
            error: None,
            bytes: 0,
            inside: None,
            statements: Vec::new(),
            findings: Vec::new(),
        }
    }

    #[test]
    fn a_load_test_names_its_peak_and_what_comes_after() {
        let test = summarized(
            "GET /".to_owned(),
            vec![
                step(10, 4000.0, 3.0, 0),
                step(50, 9000.0, 7.0, 0),
                step(200, 8500.0, 40.0, 12),
            ],
        );

        assert_eq!(test.best_connections, 50);
        assert_eq!(test.most_per_second, 9000.0);
        assert!(
            test.summary
                .contains("peaks at 9000 requests a second with 50 connections")
        );
        assert!(
            test.summary
                .contains("From 200 connections on, requests fail (12 of 1000)")
        );
        assert!(
            test.summary
                .contains("from 7.00 ms to 40.0 ms at 200 connections")
        );
    }

    #[test]
    fn a_load_test_that_never_levels_off_says_so() {
        let test = summarized(
            "GET /".to_owned(),
            vec![step(10, 4000.0, 3.0, 0), step(50, 9000.0, 7.0, 0)],
        );

        assert!(test.summary.contains("still growing"));
    }
}
