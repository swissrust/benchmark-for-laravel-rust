//! Tells the benchmark what a request cost inside the application.

use laravel::config::Section;
use laravel::http::{Next, Request, Response, middleware};

use crate::config::BenchmarkConfig;
use crate::load::{DETAIL_HEADER, QUERIES_HEADER, SERVER_HEADER, TOKEN_HEADER};

/// Measures a request that carries the benchmark's token, and answers what it cost in the
/// `x-benchmark-server` header: time, time on the thread, queries, database time, allocations.
///
/// Every other request passes through untouched and unmeasured. The provider adds this
/// middleware itself when `BENCHMARK_TOKEN` is set.
#[middleware]
pub async fn measure(
    config: Section<BenchmarkConfig>,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    let is_asked = match (config.usable_token(), request.header(TOKEN_HEADER)) {
        (Some(token), Some(given)) => is_same(token, given),
        _ => false,
    };
    if !is_asked {
        return Ok(next.run(request).await);
    }

    let detailed = request.header(DETAIL_HEADER).is_some();
    let (response, cost, statements) = crate::cost::measure(next.run(request), detailed).await;
    let response = response.with_header(SERVER_HEADER, cost.to_header());

    Ok(if detailed {
        response.with_header(QUERIES_HEADER, ascii_json(&statements))
    } else {
        response
    })
}

/// Compares in the same time whatever the guess, so that timing tells nothing about the token.
fn is_same(token: &str, given: &str) -> bool {
    let (token, given) = (token.as_bytes(), given.trim().as_bytes());

    token.len() == given.len()
        && token
            .iter()
            .zip(given)
            .fold(0, |different, (a, b)| different | (a ^ b))
            == 0
}

/// JSON a header can carry: everything outside ASCII is escaped.
fn ascii_json(value: &impl serde::Serialize) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "[]".to_owned());
    let mut ascii = String::with_capacity(json.len());

    for character in json.chars() {
        if character.is_ascii() {
            ascii.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0; 2]) {
                ascii.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }

    ascii
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_token_is_the_token() {
        let token = "0123456789abcdef0123456789abcdef";

        assert!(is_same(token, token));
        assert!(is_same(token, " 0123456789abcdef0123456789abcdef "));
        assert!(!is_same(token, "0123456789abcdef0123456789abcdeX"));
        assert!(!is_same(token, "0123456789abcdef"));
        assert!(!is_same(token, ""));
    }

    #[test]
    fn json_for_a_header_is_ascii_and_still_json() {
        let json = ascii_json(&vec!["grüße 🚀"]);

        assert!(json.is_ascii());
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&json).unwrap(),
            ["grüße 🚀"]
        );
    }
}
