//! Sends requests to the application, as many as its connections take, and times each one.

use std::time::{Duration, Instant};

use reqwest::{Client, Method, Url};

use crate::cost::{Cost, Statement};
use crate::report::{Report, Samples};

/// The header that carries the token, and asks the application for its own figures.
pub(crate) const TOKEN_HEADER: &str = "x-benchmark";
/// The header that asks for the statements a request sent to the database.
pub(crate) const DETAIL_HEADER: &str = "x-benchmark-detail";
/// The header the application answers its figures with.
pub(crate) const SERVER_HEADER: &str = "x-benchmark-server";
/// The header the application answers a request's statements with, as JSON.
pub(crate) const QUERIES_HEADER: &str = "x-benchmark-queries";

/// Headers a test can't set: they are the benchmark's own, or decide where a request goes.
const RESERVED: [&str; 5] = [
    "host",
    "content-length",
    TOKEN_HEADER,
    DETAIL_HEADER,
    "connection",
];

/// What to send, and for how long.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub(crate) method: Method,
    pub(crate) url: Url,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Option<String>,
    pub(crate) connections: usize,
    pub(crate) lasting: Duration,
    pub(crate) token: Option<String>,
}

impl Plan {
    /// The plan's name in reports, such as `GET /posts?page=2`.
    pub(crate) fn name(&self) -> String {
        let query = self
            .url
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default();

        format!("{} {}{query}", self.method, self.url.path())
    }
}

/// Reads `Name: value` headers, as the command line and agents give them.
pub(crate) fn headers_of<'a>(
    given: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<(String, String)>, String> {
    given
        .into_iter()
        .map(str::trim)
        .filter(|header| !header.is_empty())
        .map(|header| {
            let (name, value) = header
                .split_once(':')
                .ok_or_else(|| format!("`{header}` isn't a header: write it as `Name: value`."))?;
            let (name, value) = (name.trim(), value.trim());

            if RESERVED
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
            {
                return Err(format!("The `{name}` header can't be set."));
            }
            if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err()
                || reqwest::header::HeaderValue::from_str(value).is_err()
            {
                return Err(format!("`{header}` isn't a valid header."));
            }

            Ok((name.to_owned(), value.to_owned()))
        })
        .collect()
}

/// Runs the plan and reports what it measured.
///
/// One request goes first. It tells whether the application answers at all, warms the
/// connection up, and, with a token, brings back the statements a request sends to the database.
///
/// # Errors
///
/// Fails when the application doesn't answer the first request.
pub(crate) async fn run(client: &Client, plan: &Plan) -> Result<Report, String> {
    let statements = first_request(client, plan).await?;

    let started = Instant::now();
    let deadline = started + plan.lasting;
    let connections: Vec<_> = (0..plan.connections.max(1))
        .map(|_| {
            let (client, plan) = (client.clone(), plan.clone());

            tokio::spawn(async move {
                let mut samples = Samples::default();
                while Instant::now() < deadline {
                    let sent = Instant::now();
                    match send(&client, &plan, false).await {
                        Ok(answer) => samples.answered(
                            sent.elapsed(),
                            answer.status,
                            answer.bytes,
                            answer.inside,
                        ),
                        Err(error) => {
                            samples.unanswered(error);
                            // An application that is down fails at once; don't spin on it.
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                }
                samples
            })
        })
        .collect();

    let mut samples = Samples::default();
    for connection in connections {
        if let Ok(collected) = connection.await {
            samples.merge(collected);
        }
    }

    Ok(samples.into_report(
        &plan.name(),
        plan.connections.max(1) as u64,
        started.elapsed(),
        statements,
    ))
}

async fn first_request(client: &Client, plan: &Plan) -> Result<Vec<Statement>, String> {
    let answer = send(client, plan, true).await.map_err(|error| {
        format!(
            "The application doesn't answer at {}: {error}. Start it first, with `laravel serve` or `cargo run --release -- serve`.",
            plan.url.origin().ascii_serialization()
        )
    })?;

    Ok(answer.statements)
}

struct Answer {
    status: u16,
    bytes: u64,
    inside: Option<(Cost, bool)>,
    statements: Vec<Statement>,
}

async fn send(client: &Client, plan: &Plan, detailed: bool) -> Result<Answer, String> {
    let mut request = client.request(plan.method.clone(), plan.url.clone());
    for (name, value) in &plan.headers {
        request = request.header(name, value);
    }
    if let Some(token) = &plan.token {
        request = request.header(TOKEN_HEADER, token);
        if detailed {
            request = request.header(DETAIL_HEADER, "1");
        }
    }
    if let Some(body) = &plan.body {
        request = request.body(body.clone());
    }

    let response = request.send().await.map_err(|error| cause_of(&error))?;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let inside = header(SERVER_HEADER).and_then(Cost::from_header);
    let statements = header(QUERIES_HEADER)
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| cause_of(&error))?
        .len() as u64;

    Ok(Answer {
        status,
        bytes,
        inside,
        statements,
    })
}

/// The innermost reason a request failed, which is the one worth reading.
fn cause_of(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return "no answer within 30 seconds".to_owned();
    }
    let mut cause: &dyn std::error::Error = error;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    cause.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_are_read_and_the_reserved_ones_refused() {
        let headers = headers_of([
            "Cookie: session=abc; theme=dark",
            " Accept:application/json ",
            "",
        ])
        .unwrap();

        assert_eq!(
            headers,
            [
                ("Cookie".to_owned(), "session=abc; theme=dark".to_owned()),
                ("Accept".to_owned(), "application/json".to_owned())
            ]
        );
        assert!(headers_of(["Host: example.com"]).is_err());
        assert!(headers_of(["X-Benchmark: guess"]).is_err());
        assert!(headers_of(["no colon"]).is_err());
        assert!(headers_of(["Bad Name: value"]).is_err());
    }

    #[test]
    fn a_plan_is_named_after_its_request() {
        let plan = Plan {
            method: Method::GET,
            url: Url::parse("http://127.0.0.1:8000/posts?page=2").unwrap(),
            headers: Vec::new(),
            body: None,
            connections: 1,
            lasting: Duration::ZERO,
            token: None,
        };

        assert_eq!(plan.name(), "GET /posts?page=2");
    }
}
