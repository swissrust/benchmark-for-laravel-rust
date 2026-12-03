---
name: benchmark
description: Measures and optimizes the speed of a Laravel for Rust application with the benchmark-for-laravel-rust package: benchmarks of routes and code, load tests, and before/after comparisons. Use when asked to make something faster, to find out why a page or an API is slow, to check whether a change made things slower, to find an N+1 query, or to find out how much load the application takes.
---

# Benchmark

The `benchmark` crate measures the running application. Never claim that a change made something faster without a comparison that says so.

## The loop

1. **Measure first.** `benchmark_run` with `paths` and `save_as: "before"`. Read `findings` in each report: they name the problem, and for database problems the statement and the line of code that built it.
2. **Change one thing.** The smallest change that addresses the top finding.
3. **Restart the application**, so that it runs the new code. A benchmark of the old process proves nothing.
4. **Measure again.** `benchmark_run` with the same `paths`, `connections`, and `seconds`, and `compare_with: "before"`.
5. **Keep or revert.** Keep the change when the verdict is `faster`. On `same`, measure for more seconds before deciding. On `slower`, revert.

Report the numbers from the comparison (`p50` before and after, and the percent), not adjectives.

## Which tool

| Question | Tool |
| --- | --- |
| Why is this page slow? Did my change help? | `benchmark_run` |
| How many users can this take? Where does it break? | `benchmark_load` |
| Is this query or function faster written another way? | `benchmark_code` |
| What changed between two saved runs? What is saved? | `benchmark_compare` |

From a terminal, the same as `laravel bench:run`, `bench:load`, `bench:code`, and `bench:compare`. They take `--json`.

## Reading a report

- `latency.p50` is the usual request, `p95` and `p99` the slow ones. Compare medians first.
- `inside` is what one request cost in the application, on average: `queries`, `database_ms`, `busy_ms` (time computing), `ms` (total). `inside.ms - inside.busy_ms` is time waiting, mostly for the database.
- `statements` lists what one request sent to the database, with `times` and `location`. `times` of 5 or more for one statement is an N+1: load the relationship eagerly, or fetch the rows in one query.
- `inside` is `null` when the application has no `BENCHMARK_TOKEN`. Ask the user to set one (32 characters or more) and restart; don't invent one in a committed file.
- `inside.debug_build: true` means the numbers are of a debug build. Comparisons still hold, absolute numbers don't. For real numbers the user runs `cargo run --release -- serve`.

## What the findings ask for

| Finding | Usual fix |
| --- | --- |
| The same statement many times | Eager loading, or one query with `where in` |
| The database takes most of the request | An index for the statement's `where` and `order by`, fewer columns, caching what rarely changes |
| Held its thread without a break | Move hashing, image work, file reading, and other blocking work to `tokio::task::spawn_blocking` |
| CPU-bound | Less serialization and cloning, cached rendering |
| Allocates many times | Borrow instead of cloning, reserve capacity, reuse buffers |
| Requests wait before the application handles them | The server is saturated at that many connections: this is its limit, not a bug in the handler |
| Every answer was a redirect | The page is behind a login: pass `headers` with a session cookie or a token the user gives you |
| Answered with 429 | The rate limiter throttles the test: ask the user before changing a limit |

## Code benchmarks

To compare two ways of writing something, register both and run them:

```rust
benchmark::bench("orders.open_count", || async {
    laravel::db::query!("SELECT COUNT(*) FROM orders WHERE status = 'open'")
        .scalar::<i64>()
        .await
});
```

Register them where the application registers its services. The closure runs many times, so it must not leave data behind. Remove benchmarks that were only needed for one comparison.

## Limits

- The tools only send `GET` requests, to this machine or to hosts in `BENCHMARK_HOSTS`. Don't add a host to that list yourself: it must be the user's own server.
- One call measures for 40 seconds in total: paths times seconds. Measure few paths at a time.
- `laravel bench:load --method POST` runs the request for real, thousands of times. Only with the user's say, against a database that can be thrown away.
- Two runs of unchanged code differ by a few percent. A difference under the threshold is `same`, and that is the honest answer.
