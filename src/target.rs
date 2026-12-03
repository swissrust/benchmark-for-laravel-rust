//! Which application the requests go to, and why nothing else can be reached.
//!
//! A load test sends as many requests as it can. Pointed at somebody else's server, that is an
//! attack. So the target is this machine, or a host the application's owner listed by name, and
//! neither a path nor a redirect leads anywhere else.

use std::net::SocketAddr;
use std::time::Duration;

use reqwest::Url;

use crate::config::BenchmarkConfig;

/// The application under test.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    base: Url,
    /// The addresses the host's name stood for when it was checked. Requests go to these, so
    /// the name can't come to mean another machine between the check and the test.
    pinned: Vec<SocketAddr>,
}

impl Target {
    /// The target the configuration names, or the address the server listens on.
    pub(crate) async fn of(
        config: &BenchmarkConfig,
        listens_on: (&str, u16),
    ) -> Result<Self, String> {
        let address = match config.url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => url.to_owned(),
            _ => own_address(listens_on.0, listens_on.1),
        };
        let base =
            Url::parse(&address).map_err(|error| format!("`{address}` isn't a URL: {error}."))?;

        if !matches!(base.scheme(), "http" | "https") {
            return Err(format!("`{address}` must start with http:// or https://."));
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err("The benchmark's URL must not hold a user name or a password.".to_owned());
        }
        let host = base
            .host_str()
            .ok_or_else(|| format!("`{address}` names no host."))?
            .to_owned();
        let port = base.port_or_known_default().unwrap_or(80);

        if is_listed(&host, config.hosts.as_deref().unwrap_or_default()) {
            return Ok(Self {
                base,
                pinned: Vec::new(),
            });
        }

        let name = host.trim_start_matches('[').trim_end_matches(']');
        let pinned: Vec<SocketAddr> = tokio::net::lookup_host((name, port))
            .await
            .map_err(|error| format!("`{host}` can't be looked up: {error}."))?
            .collect();

        if pinned.is_empty() || !pinned.iter().all(|address| address.ip().is_loopback()) {
            return Err(format!(
                "`{host}` isn't this machine. Benchmarks and load tests only run against hosts that are yours: \
                 add it to BENCHMARK_HOSTS if it is."
            ));
        }

        Ok(Self { base, pinned })
    }

    /// The URL of a path of the application, such as `/posts?page=2`.
    pub(crate) fn url(&self, path: &str) -> Result<Url, String> {
        if !path.starts_with('/') {
            return Err(format!("`{path}` isn't a path: a path starts with `/`."));
        }
        let url = self
            .base
            .join(path)
            .map_err(|error| format!("`{path}` isn't a path: {error}."))?;

        if url.origin() != self.base.origin() {
            return Err(format!("`{path}` leads away from the application."));
        }

        Ok(url)
    }

    /// The application's address.
    #[cfg(test)]
    pub(crate) fn address(&self) -> String {
        self.base.origin().ascii_serialization()
    }

    /// A client that only talks to the target: it follows no redirects.
    pub(crate) fn client(&self, connections: usize) -> Result<reqwest::Client, String> {
        let _ = rustls::crypto::ring::default_provider().install_default();

        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(connections)
            .tcp_nodelay(true)
            .timeout(Duration::from_secs(30))
            .user_agent(concat!(
                "benchmark-for-laravel-rust/",
                env!("CARGO_PKG_VERSION")
            ));

        if let (Some(host), false) = (self.base.host_str(), self.pinned.is_empty()) {
            builder = builder.resolve_to_addrs(host, &self.pinned);
        }

        builder
            .build()
            .map_err(|error| format!("The HTTP client couldn't be set up: {error}."))
    }
}

fn own_address(host: &str, port: u16) -> String {
    match host {
        "0.0.0.0" | "" => format!("http://127.0.0.1:{port}"),
        "::" => format!("http://[::1]:{port}"),
        host if host.contains(':') => format!("http://[{host}]:{port}"),
        host => format!("http://{host}:{port}"),
    }
}

fn is_listed(host: &str, listed: &str) -> bool {
    listed
        .split(',')
        .map(str::trim)
        .any(|allowed| !allowed.is_empty() && allowed.eq_ignore_ascii_case(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: Option<&str>, hosts: Option<&str>) -> BenchmarkConfig {
        BenchmarkConfig {
            url: url.map(str::to_owned),
            hosts: hosts.map(str::to_owned),
            token: None,
            paths: None,
            connections: 8,
            seconds: 5,
            storage: "storage/benchmark".to_owned(),
            agent_tools: None,
        }
    }

    #[tokio::test]
    async fn the_server_s_own_address_is_the_default() {
        let target = Target::of(&config(None, None), ("0.0.0.0", 8000))
            .await
            .unwrap();

        assert_eq!(target.address(), "http://127.0.0.1:8000");
    }

    #[tokio::test]
    async fn another_machine_is_refused_unless_it_is_listed() {
        let refused = Target::of(
            &config(Some("http://192.0.2.10:8000"), None),
            ("127.0.0.1", 8000),
        )
        .await;
        let listed = Target::of(
            &config(
                Some("https://staging.example.com"),
                Some("other.test, Staging.example.com"),
            ),
            ("127.0.0.1", 8000),
        )
        .await;

        assert!(refused.unwrap_err().contains("BENCHMARK_HOSTS"));
        assert_eq!(listed.unwrap().address(), "https://staging.example.com");
    }

    #[tokio::test]
    async fn odd_urls_are_refused() {
        for url in [
            "ftp://127.0.0.1",
            "http://user:secret@127.0.0.1",
            "not a url",
        ] {
            assert!(
                Target::of(&config(Some(url), None), ("127.0.0.1", 8000))
                    .await
                    .is_err(),
                "{url}"
            );
        }
    }

    #[tokio::test]
    async fn a_path_never_leads_to_another_host() {
        let target = Target::of(&config(None, None), ("127.0.0.1", 8000))
            .await
            .unwrap();

        assert_eq!(
            target.url("/posts?page=2").unwrap().as_str(),
            "http://127.0.0.1:8000/posts?page=2"
        );
        for path in [
            "//example.com/",
            "/\\example.com/",
            "http://example.com/",
            "posts",
        ] {
            assert!(target.url(path).is_err(), "{path}");
        }
    }
}
