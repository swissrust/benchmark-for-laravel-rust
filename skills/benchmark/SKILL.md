---
name: benchmark
description: Measures and optimizes the speed of a Laravel for Rust application with the benchmark-for-laravel-rust package, which runs benchmarks of routes and of code, load tests, and before/after comparisons against a saved baseline with a verdict of faster, slower, or same. Use when asked to make a page, a route, an API, or a query faster, to find out why something is slow, to find an N+1 query, to check whether a change made things slower ("did this help", "is there a regression"), to find out how much load or how many users the application takes, or to add a performance check to CI.
---

# Benchmark

The `benchmark` crate measures the running application from outside, and the application tells what each request cost inside: queries, database time, time on the thread, allocations.

Reach for it to answer "is it slow, why, and did my change help" with numbers. Never claim that a change made something faster without a comparison that says so.

Not the right tool for:

- what production does all day: that is monitoring (`monitor-for-laravel-rust`);
- which function inside a handler is slow: a profiler such as `cargo flamegraph`;
- a hot loop to the nanosecond: `criterion` or `divan`;
- scenarios with several steps, think time, or load from several machines.

## Before measuring

- The application must be running (`cargo run --release -- serve`, or a debug build while iterating). Requests go to the address it listens on, or to `BENCHMARK_URL`.
- The MCP tools are offered while `APP_DEBUG` is on, or with `BENCHMARK_AGENT_TOOLS=true`. If they are missing, use the commands.
- `inside` figures and most findings need `BENCHMARK_TOKEN` (32 characters or more, `openssl rand -hex 32`) in the application's environment, and a restart. Ask the user to set it; don't write one into a committed file.

## The loop

1. **Measure and save a baseline.** `benchmark_run` with `paths: "/posts"` and `save_as: "before"`. Read `findings` in each report: they name the problem, and for database problems the statement and the line of code that built it.
2. **Change one thing.** The smallest change that addresses the top finding.
3. **Rebuild and restart the application**, so that it runs the new code. A benchmark of the old process proves nothing.
4. **Compare.** `benchmark_run` with the same `paths`, `connections`, and `seconds`, and `compare_with: "before"`.
5. **Keep or revert.** Keep the change when the verdict is `faster`. On `same`, measure for more seconds before deciding. On `slower`, revert.

Report the numbers from the comparison (`p50` before and after, and the percent), not adjectives.

From a terminal, the same loop:

```sh
laravel bench:run /posts --save before
# change the code, restart the application
laravel bench:run /posts --compare before
```

## Tools and commands

| Question | Tool | Arguments | Command |
| --- | --- | --- | --- |
| Why is this page slow? Did my change help? | `benchmark_run` | `paths` (separated by commas), `connections`, `seconds`, `headers`, `save_as`, `compare_with` | `bench:run [paths]` |
| How much load does it take? Where does it break? | `benchmark_load` | `path`, `steps` (such as `10,50,100`), `seconds`, `headers` | `bench:load <path>` |
| Is this query or function faster written another way? | `benchmark_code` | `filter`, `seconds`, `save_as`, `compare_with` | `bench:code [filter]` |
| What changed between two saved runs? What is saved? | `benchmark_compare` | `before`, `after`, `threshold`; without names it lists what is saved | `bench:compare <before> <after>` |

- Give `benchmark_run` its `paths`. Without them it only knows `BENCHMARK_PATHS`; the command falls back to every `GET` route without parameters.
- `headers` is one `Name: value` a line: `Cookie: laravel_session=...` or `Authorization: Bearer ...` for pages behind a login. `Host`, `Connection`, and `Content-Length` can't be set.
- The commands take `--json` and `--seconds`. `bench:run` and `bench:code` take `--save`, `--compare`, and `--threshold` (percent, 10 by default); `bench:run` and `bench:load` take `-H`; `bench:run` takes `--connections`, `bench:load` takes `--steps`. Exit codes: `0` fine, `1` something got slower or requests failed in a load test, `2` the benchmark couldn't run.
- `compare_with` in `benchmark_run` and `benchmark_code` compares with a threshold of 10 percent. For another threshold, save both runs and call `benchmark_compare`.
- Saved results are JSON files in `storage/benchmark` (`BENCHMARK_STORAGE`). Names are plain, such as `before` or `main`: letters, digits, `_`, `-`, and `.`, 64 characters at most.

## Reading a report

- `benchmark_run` and `benchmark_code` answer with `reports`, one for each path or benchmark, after `comparison` (with `compare_with`), `saved_as` (with `save_as`), and a `note` when no report has `inside`. `benchmark_load` answers with `load_test`: its `steps` (a report each), `best_connections`, `most_per_second`, and a `summary` in words. `benchmark_compare` answers with `comparison`, or with `saved`, the names, when it is given no two names.
- `latency.p50` is the usual request, `p95` and `p99` the slow ones, in milliseconds. Compare medians first.
- `inside` is what one request cost in the application, on average: `queries`, `database_ms`, `busy_ms` (time computing), `ms` (total), `longest_poll_ms`, `allocations`. `inside.ms - inside.busy_ms` is time waiting, mostly for the database.
- `statements` lists what one request sent to the database, with `sql`, `times`, and `location`. `times` of 5 or more for one statement is an N+1: load the relationship eagerly, or fetch the rows in one query.
- `inside` is `null` when the application has no usable `BENCHMARK_TOKEN`.
- `inside.debug_build: true` means the numbers are of a debug build. Comparisons still hold, absolute numbers don't.
- `inside.allocations` is `null` unless `src/main.rs` wraps the allocator: `#[global_allocator] static ALLOCATOR: benchmark::Allocator = benchmark::Allocator::system();`
- In a comparison, `changes[].verdict` is `faster`, `slower`, `same`, `new`, or `gone`; `regressed` is `true` when anything is `slower`. More queries a request or new failures count as `slower` whatever the timings.

## What the findings ask for

| Finding | Usual fix |
| --- | --- |
| The same statement many times | Eager loading, or one query with `where in` |
| The database takes most of the request | An index for the statement's `where` and `order by`, fewer columns, caching what rarely changes |
| Held its thread without a break | Move hashing, image work, file reading, and other blocking work to `tokio::task::spawn_blocking` |
| CPU-bound | Less serialization and cloning, cached rendering |
| Allocates many times | Borrow instead of cloning, reserve capacity, reuse buffers |
| Requests wait before the application handles them | The server is saturated at that many connections: this is its limit, not a bug in the handler |
| Every answer was a redirect or a 4xx | The page is behind a login, or the path is wrong: pass `headers` with a session cookie or a token the user gives you |
| Answered with 429 | The rate limiter throttles the test: ask the user before changing a limit |

## Code benchmarks

To compare two ways of writing something smaller than a request, register it where the application registers its services, and run it with `benchmark_code` or `laravel bench:code orders`:

```rust
benchmark::bench("orders.open_count", || async {
    laravel::db::query!("SELECT COUNT(*) FROM orders WHERE status = 'open'")
        .scalar::<i64>()
        .await
});
```

The closure returns a `Result`; its `Ok` value is dropped and an error stops the benchmark. It runs many times, so it must not leave data behind. The report is named `code orders.open_count`. The code runs in the process that runs the benchmark, so rebuild before comparing. Remove benchmarks that were only needed for one comparison.

In CI, `laravel bench:code --compare main --threshold 25` exits with `1` when something got slower. Commit the saved results, measured on the same kind of machine.

## Mistakes to avoid

- Comparing without a rebuild and a restart: both runs then measure the old code.
- Comparing with other `connections` than the baseline: the comparison then notes that the timings aren't comparable.
- Measuring many paths in one call. One call measures for 40 seconds in total (paths, steps, or benchmarks times seconds; 3 seconds each by default, 2 for code), with 200 connections at most, and a caller may call each of the three measuring tools 6 times a minute.
- Trusting a difference of a few percent. Two runs of unchanged code differ by that much. A difference under the threshold is `same`, and that is the honest answer; raise `seconds` to see finer differences.
- Reading the steps of a load test beyond its peak. Read the step where requests a second peak.
- Adding a host to `BENCHMARK_HOSTS` yourself. Requests only go to this machine; another host must be the user's own server, listed by the user.
- Running `laravel bench:load --method POST`. The tools only send `GET`; the command runs the request for real, thousands of times. Only with the user's say, against a database that can be thrown away.

Configuration, all findings and their thresholds, and how to read the numbers: see the README sections "Configuration", "Findings", and "Reading the numbers".
