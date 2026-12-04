# Changelog

## 0.3.0

- Needs Laravel for Rust 0.2 and MCP for Laravel Rust 2. An application on Laravel for Rust 0.1 stays on version 0.2 of this package. Nothing else changes: no code or configuration of an application needs to be touched for this package.

## 0.2.0

- The tools for agents need an ability from callers with a token of their own: `benchmark.read` for `benchmark_compare`; `benchmark.run` for `benchmark_run`, `benchmark_load`, `benchmark_code`. Nothing changes for `MCP_TOKEN` and for `mcp:serve`.
- One caller may call `benchmark_run` and `benchmark_load` and `benchmark_code` 6 times a minute.
- Needs MCP for Laravel Rust 1.2.

## 0.1.0

- `bench:run` measures paths of the running application: requests a second, latency percentiles, failures. Without paths, every `GET` route without parameters.
- With `BENCHMARK_TOKEN`, the application tells what each request cost inside: queries, database time, time on the thread, the longest poll, and the statements a request repeats, with the line that built them.
- `benchmark::Allocator` counts allocations a request.
- `bench:load` load-tests one path with more and more connections, and tells where the application stops keeping up.
- `bench:code` runs code registered with `benchmark::bench` inside the application.
- `--save` and `--compare` keep results under a name and tell what got faster or slower; `bench:compare` compares two saved sets. The exit code fails a CI job.
- Findings say in words what the numbers point at: a likely N+1, a blocked thread, a saturated server, a rate limiter in the way.
- The tools `benchmark_run`, `benchmark_load`, `benchmark_code`, and `benchmark_compare` for agents, offered while `APP_DEBUG` is on, and an agent skill.
- Requests only go to this machine, or to hosts listed in `BENCHMARK_HOSTS`. Redirects aren't followed.
