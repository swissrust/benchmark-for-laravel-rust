//! What a benchmark found: the numbers, and what they point at.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cost::{Cost, Statement};

/// What one benchmark measured: a path of the application under load, or a piece of code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// What was measured, such as `GET /posts` or `code posts.index`.
    pub name: String,
    /// How many connections sent requests at once. `1` for code.
    pub connections: u64,
    /// How long the measurement ran.
    pub seconds: f64,
    /// How many requests were answered, or how often the code ran.
    pub requests: u64,
    /// Requests, or runs, a second.
    pub per_second: f64,
    /// How long one request took as the client saw it, or one run of the code.
    pub latency: Latency,
    /// How many answers had each status. Requests that got no answer are under `failed`.
    pub statuses: BTreeMap<String, u64>,
    /// Requests without an answer, plus answers with a status from 500.
    pub failed: u64,
    /// The first thing that went wrong, when something did.
    pub error: Option<String>,
    /// The size of one answer's body, in bytes.
    pub bytes: u64,
    /// What one request cost inside the application. Only with `BENCHMARK_TOKEN`, and for code.
    pub inside: Option<Inside>,
    /// The statements one request sent to the database, most repeated first.
    pub statements: Vec<Statement>,
    /// What the numbers point at, in words.
    pub findings: Vec<String>,
}

/// How long one request or run took, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Latency {
    pub min: f64,
    pub mean: f64,
    /// Half of the requests were faster than this.
    pub p50: f64,
    pub p90: f64,
    pub p95: f64,
    /// One in a hundred requests was slower than this.
    pub p99: f64,
    pub max: f64,
}

/// What one request, or one run of the code, cost inside the application, on average.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Inside {
    /// From the first middleware to the answer, in milliseconds.
    pub ms: f64,
    /// The time the work held its thread. The rest it waited: for the database, another
    /// service, or its turn.
    pub busy_ms: f64,
    /// The longest the work held its thread without a break, over all requests.
    pub longest_poll_ms: f64,
    /// Database queries a request.
    pub queries: f64,
    /// The time the database took a request.
    pub database_ms: f64,
    /// Allocations a request. Only with [`Allocator`](crate::Allocator) installed.
    pub allocations: Option<f64>,
    /// Bytes allocated a request.
    pub allocated_bytes: Option<f64>,
    /// Whether the application is a debug build, whose numbers say little.
    pub debug_build: bool,
}

/// What one connection, or one run of code, collected.
#[derive(Debug, Default)]
pub(crate) struct Samples {
    /// How long each request took, in microseconds.
    latencies: Vec<u32>,
    statuses: BTreeMap<u16, u64>,
    unanswered: u64,
    error: Option<String>,
    bytes: u64,
    inside: Sum,
}

#[derive(Debug, Default)]
struct Sum {
    count: u64,
    took: u64,
    busy: u64,
    longest_poll: u64,
    queries: u64,
    database: u64,
    allocations: u64,
    allocated: u64,
    counts_allocations: bool,
    debug_build: bool,
}

impl Samples {
    /// An answered request.
    pub(crate) fn answered(
        &mut self,
        took: Duration,
        status: u16,
        bytes: u64,
        inside: Option<(Cost, bool)>,
    ) {
        self.latencies
            .push(u32::try_from(took.as_micros()).unwrap_or(u32::MAX));
        *self.statuses.entry(status).or_default() += 1;
        self.bytes += bytes;

        if let Some((cost, debug_build)) = inside {
            self.inside.add(cost, debug_build);
        }
        if status >= 500 && self.error.is_none() {
            self.error = Some(format!("The application answered with status {status}."));
        }
    }

    /// A request that got no answer.
    pub(crate) fn unanswered(&mut self, error: String) {
        // Why nothing came back says more than a status does, so it replaces one.
        if self.unanswered == 0 {
            self.error = Some(error);
        }
        self.unanswered += 1;
    }

    /// A run of code, measured inside the application.
    pub(crate) fn ran(&mut self, cost: Cost) {
        self.latencies
            .push(u32::try_from(cost.took).unwrap_or(u32::MAX));
        self.inside.add(cost, cfg!(debug_assertions));
    }

    pub(crate) fn merge(&mut self, other: Samples) {
        self.latencies.extend(other.latencies);
        for (status, count) in other.statuses {
            *self.statuses.entry(status).or_default() += count;
        }
        self.unanswered += other.unanswered;
        self.error = self.error.take().or(other.error);
        self.bytes += other.bytes;

        let (sum, more) = (&mut self.inside, other.inside);
        sum.count += more.count;
        sum.took += more.took;
        sum.busy += more.busy;
        sum.longest_poll = sum.longest_poll.max(more.longest_poll);
        sum.queries += more.queries;
        sum.database += more.database;
        sum.allocations += more.allocations;
        sum.allocated += more.allocated;
        sum.counts_allocations |= more.counts_allocations;
        sum.debug_build |= more.debug_build;
    }

    pub(crate) fn into_report(
        mut self,
        name: &str,
        connections: u64,
        lasted: Duration,
        statements: Vec<Statement>,
    ) -> Report {
        self.latencies.sort_unstable();
        let requests = self.latencies.len() as u64;
        let seconds = lasted.as_secs_f64();
        let server_errors: u64 = self
            .statuses
            .iter()
            .filter(|(status, _)| **status >= 500)
            .map(|(_, count)| count)
            .sum();

        let mut report = Report {
            name: name.to_owned(),
            connections,
            seconds: rounded(seconds),
            requests,
            per_second: if seconds > 0.0 {
                rounded(requests as f64 / seconds)
            } else {
                0.0
            },
            latency: latency_of(&self.latencies),
            statuses: self
                .statuses
                .iter()
                .map(|(status, count)| (status.to_string(), *count))
                .collect(),
            failed: self.unanswered + server_errors,
            error: self.error,
            bytes: self.bytes.checked_div(requests).unwrap_or(0),
            inside: self.inside.average(),
            statements,
            findings: Vec::new(),
        };
        if self.unanswered > 0 {
            report.statuses.insert("failed".to_owned(), self.unanswered);
        }
        report.findings = findings(&report);
        report
    }
}

impl Sum {
    fn add(&mut self, cost: Cost, debug_build: bool) {
        self.count += 1;
        self.took += cost.took;
        self.busy += cost.busy;
        self.longest_poll = self.longest_poll.max(cost.longest_poll);
        self.queries += cost.queries;
        self.database += cost.database;
        if let Some((times, bytes)) = cost.allocations {
            self.allocations += times;
            self.allocated += bytes;
            self.counts_allocations = true;
        }
        self.debug_build |= debug_build;
    }

    fn average(&self) -> Option<Inside> {
        if self.count == 0 {
            return None;
        }
        let each = |total: u64| total as f64 / self.count as f64;

        Some(Inside {
            ms: rounded(each(self.took) / 1000.0),
            busy_ms: rounded(each(self.busy) / 1000.0),
            longest_poll_ms: rounded(self.longest_poll as f64 / 1000.0),
            queries: rounded(each(self.queries)),
            database_ms: rounded(each(self.database) / 1000.0),
            allocations: self
                .counts_allocations
                .then(|| each(self.allocations).round()),
            allocated_bytes: self
                .counts_allocations
                .then(|| each(self.allocated).round()),
            debug_build: self.debug_build,
        })
    }
}

/// Milliseconds with as many decimals as the size of the number deserves.
pub(crate) fn ms(value: f64) -> String {
    if value < 10.0 {
        format!("{value:.2} ms")
    } else if value < 100.0 {
        format!("{value:.1} ms")
    } else {
        format!("{value:.0} ms")
    }
}

/// Three decimals are as exact as these numbers get.
fn rounded(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn latency_of(sorted: &[u32]) -> Latency {
    let Some((first, last)) = sorted.first().zip(sorted.last()) else {
        return Latency::default();
    };
    let ms = |micros: f64| rounded(micros / 1000.0);
    let at = |share: f64| {
        let position = (share * sorted.len() as f64).ceil() as usize;
        ms(f64::from(sorted[position.clamp(1, sorted.len()) - 1]))
    };
    let total: u64 = sorted.iter().map(|micros| u64::from(*micros)).sum();

    Latency {
        min: ms(f64::from(*first)),
        mean: ms(total as f64 / sorted.len() as f64),
        p50: at(0.50),
        p90: at(0.90),
        p95: at(0.95),
        p99: at(0.99),
        max: ms(f64::from(*last)),
    }
}

/// What the numbers point at. Each finding says what was seen and what to try, so that a person
/// or an agent can act on it.
fn findings(report: &Report) -> Vec<String> {
    let mut findings = Vec::new();
    let of = |prefix: char| -> u64 {
        report
            .statuses
            .iter()
            .filter(|(status, _)| status.starts_with(prefix))
            .map(|(_, count)| count)
            .sum()
    };
    let total = report.requests + report.statuses.get("failed").copied().unwrap_or(0);

    if let Some(unanswered) = report.statuses.get("failed") {
        findings.push(format!(
            "{unanswered} of {total} requests got no answer ({}). The numbers describe the answered ones only.",
            report.error.as_deref().unwrap_or("unknown error")
        ));
    }
    if of('5') > 0 {
        findings.push(format!(
            "{} of {total} requests failed with a 5xx status: fix the error before reading the timings, a failing request is often a fast one.",
            of('5')
        ));
    }
    if let Some(throttled) = report.statuses.get("429") {
        findings.push(format!(
            "{throttled} requests were answered with 429: the application's rate limiter throttles the test, so this measures the limiter. Raise or lift the limit for the test."
        ));
    }
    if of('3') > 0 && of('2') == 0 {
        findings.push(
            "Every answer was a redirect: this measures the redirect, not the page behind it. For a page behind a login, pass a session cookie or a token with a header."
                .to_owned(),
        );
    }
    if of('4') > report.statuses.get("429").copied().unwrap_or(0) && of('2') == 0 {
        findings.push(
            "Every answer was a 4xx: check the path, and whether the request needs a header such as a cookie or a token."
                .to_owned(),
        );
    }

    if let Some(statement) = report
        .statements
        .iter()
        .find(|statement| statement.times >= 5)
    {
        findings.push(format!(
            "One request ran the same statement {} times ({}, built at {}): a likely N+1. Load the relationship eagerly or fetch the rows in one query.",
            statement.times, statement.sql, statement.location
        ));
    }

    if let Some(inside) = &report.inside {
        if inside.debug_build {
            findings.push(
                "The application is a debug build, which is many times slower: measure a release build (`cargo run --release -- serve`)."
                    .to_owned(),
            );
        }
        if inside.queries >= 15.0 {
            findings.push(format!(
                "One request runs {:.0} queries: combine them, or cache what rarely changes.",
                inside.queries
            ));
        }
        if inside.ms >= 1.0 && inside.database_ms / inside.ms >= 0.6 {
            findings.push(format!(
                "The database takes {:.0}% of the request ({} of {}): look at the statements, their indexes, and what could be cached.",
                100.0 * inside.database_ms / inside.ms,
                ms(inside.database_ms),
                ms(inside.ms)
            ));
        }
        if !inside.debug_build && inside.longest_poll_ms >= 5.0 {
            findings.push(format!(
                "A request held its thread for {} without a break, which stalls every other request on that thread: move blocking or CPU-heavy work to `tokio::task::spawn_blocking`.",
                ms(inside.longest_poll_ms)
            ));
        }
        if inside.ms >= 5.0
            && inside.busy_ms / inside.ms >= 0.8
            && inside.database_ms / inside.ms < 0.3
        {
            findings.push(format!(
                "The request is CPU-bound: {} of {} are spent computing, not waiting. Look at rendering, serialization, and hashing.",
                ms(inside.busy_ms),
                ms(inside.ms)
            ));
        }
        if let (Some(allocations), Some(bytes)) = (inside.allocations, inside.allocated_bytes)
            && allocations >= 5000.0
        {
            findings.push(format!(
                "One request allocates {allocations:.0} times ({:.0} KiB): reuse buffers, avoid cloning, and borrow where possible.",
                bytes / 1024.0
            ));
        }
        if report.connections > 1
            && inside.ms > 0.0
            && report.latency.p50 >= 3.0 * inside.ms
            && report.latency.p50 >= 2.0
        {
            findings.push(format!(
                "Requests wait before the application handles them: the client sees {}, the application works {}. The server is saturated at {} connections.",
                ms(report.latency.p50),
                ms(inside.ms),
                report.connections
            ));
        }
    }

    if report.latency.p50 > 0.0
        && report.latency.p99 >= 20.0
        && report.latency.p99 >= 8.0 * report.latency.p50
    {
        findings.push(format!(
            "The slowest requests take far longer than the usual one (p99 {}, p50 {}): look for locks, a pool that runs out of connections, or work that blocks a thread.",
            ms(report.latency.p99),
            ms(report.latency.p50)
        ));
    }
    if report.bytes >= 512 * 1024 {
        findings.push(format!(
            "One answer is {} KiB: paginate, or send less.",
            report.bytes / 1024
        ));
    }

    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cost(took: u64, queries: u64, database: u64) -> Cost {
        Cost {
            took,
            busy: took / 10,
            longest_poll: 50,
            queries,
            database,
            allocations: None,
        }
    }

    #[test]
    fn percentiles_are_read_from_the_sorted_samples() {
        let mut samples = Samples::default();
        for ms in 1..=100u64 {
            samples.answered(Duration::from_millis(ms), 200, 10, None);
        }

        let report = samples.into_report("GET /", 4, Duration::from_secs(2), Vec::new());

        assert_eq!(report.requests, 100);
        assert_eq!(report.per_second, 50.0);
        assert_eq!(report.latency.min, 1.0);
        assert_eq!(report.latency.p50, 50.0);
        assert_eq!(report.latency.p95, 95.0);
        assert_eq!(report.latency.p99, 99.0);
        assert_eq!(report.latency.max, 100.0);
        assert_eq!(report.bytes, 10);
        assert!(report.inside.is_none());
        assert!(report.findings.is_empty(), "{:?}", report.findings);
    }

    #[test]
    fn nothing_measured_is_all_zeros() {
        let report = Samples::default().into_report("GET /", 1, Duration::ZERO, Vec::new());

        assert_eq!(report.requests, 0);
        assert_eq!(report.per_second, 0.0);
        assert_eq!(report.latency, Latency::default());
    }

    #[test]
    fn failures_and_repeated_statements_are_pointed_out() {
        let mut samples = Samples::default();
        samples.answered(
            Duration::from_millis(4),
            200,
            0,
            Some((cost(4000, 21, 3000), false)),
        );
        samples.answered(
            Duration::from_millis(4),
            500,
            0,
            Some((cost(4000, 21, 3000), false)),
        );
        samples.unanswered("connection refused".to_owned());
        let statements = vec![Statement {
            sql: "select * from users where id = ?".to_owned(),
            location: "src/http/handlers/posts.rs:42".to_owned(),
            times: 20,
            ms: 2.5,
        }];

        let report = samples.into_report("GET /posts", 2, Duration::from_secs(1), statements);
        let findings = report.findings.join("\n");

        assert_eq!(report.failed, 2);
        assert_eq!(report.statuses["failed"], 1);
        assert!(
            findings.contains("got no answer (connection refused)"),
            "{findings}"
        );
        assert!(findings.contains("5xx"), "{findings}");
        assert!(findings.contains("20 times"), "{findings}");
        assert!(
            findings.contains("src/http/handlers/posts.rs:42"),
            "{findings}"
        );
        assert!(findings.contains("21 queries"), "{findings}");
        assert!(findings.contains("The database takes 75%"), "{findings}");
    }

    #[test]
    fn redirects_and_throttling_are_pointed_out() {
        let mut redirected = Samples::default();
        redirected.answered(Duration::from_millis(1), 302, 0, None);
        let mut throttled = Samples::default();
        throttled.answered(Duration::from_millis(1), 200, 0, None);
        throttled.answered(Duration::from_millis(1), 429, 0, None);

        let redirected =
            redirected.into_report("GET /dashboard", 1, Duration::from_secs(1), Vec::new());
        let throttled = throttled.into_report("GET /api", 1, Duration::from_secs(1), Vec::new());

        assert!(redirected.findings[0].contains("redirect"));
        assert!(throttled.findings[0].contains("rate limiter"));
        assert_eq!(throttled.findings.len(), 1);
    }
}
