# Benchmark for Laravel Rust

[![Tests](https://github.com/swissrust/benchmark-for-laravel-rust/actions/workflows/tests.yml/badge.svg)](https://github.com/swissrust/benchmark-for-laravel-rust/actions/workflows/tests.yml)
[![Crates.io](https://img.shields.io/crates/v/benchmark-for-laravel-rust.svg)](https://crates.io/crates/benchmark-for-laravel-rust)
[![License](https://img.shields.io/crates/l/benchmark-for-laravel-rust.svg)](LICENSE.md)

Benchmarks and load tests for [Laravel for Rust](https://laravel.com/rust) applications. Measure your routes and your code, see what a request costs inside, keep results to compare against, and let an AI agent optimize with numbers instead of guesses.

A page feels slow. A load tool such as `wrk` or `ab` tells you how slow, as one number from outside. It doesn't tell you whether the time went to the database, to your handler, or to waiting for a free thread, and after your fix it doesn't tell you whether the difference is real or noise. This package measures the running application from outside and asks it what each request cost inside:

```sh
laravel bench:run
```

```text
┌──────────────────┬────────────┬─────────┬─────────┬─────────┬─────────┬──────────┬─────────────┬────────┐
│ Measured         ┆ Per second ┆ p50     ┆ p95     ┆ p99     ┆ Queries ┆ Database ┆ Allocations ┆ Failed │
╞══════════════════╪════════════╪═════════╪═════════╪═════════╪═════════╪══════════╪═════════════╪════════╡
│ GET /            ┆ 1079       ┆ 0.79 ms ┆ 23.2 ms ┆ 123 ms  ┆ 2.0     ┆ 6.77 ms  ┆ -           ┆ 0      │
│ GET /api/version ┆ 7937       ┆ 1.00 ms ┆ 1.15 ms ┆ 1.57 ms ┆ 0.0     ┆ 0.00 ms  ┆ -           ┆ 0      │
│ GET /todo        ┆ 854        ┆ 1.20 ms ┆ 33.1 ms ┆ 143 ms  ┆ 3.0     ┆ 8.51 ms  ┆ -           ┆ 0      │
└──────────────────┴────────────┴─────────┴─────────┴─────────┴─────────┴──────────┴─────────────┴────────┘
! GET /: The database takes 96% of the request (6.77 ms of 7.05 ms): look at the statements, their indexes, and what could be cached.
! GET /todo: The slowest requests take far longer than the usual one (p99 143 ms, p50 1.20 ms): look for locks, a pool that runs out of connections, or work that blocks a thread.
```

That is an example of the report, shortened, from an application with SQLite on a laptop. Your numbers will differ; the point is that every line says what to look at next.

What you gain over a load tool and a stopwatch:

- **The cause, not only the number.** Queries, database time, and time on the thread of one request, and for a repeated statement the line of your code that built it.
- **A verdict after a change.** `bench:run --save main` before, `bench:run --compare main` after: each path is `faster`, `slower`, or `same`, and `slower` fails a CI job.
- **A check for agents.** An agent measures, changes the code, and measures again, so a change stays only when the comparison says `faster`.
- **No script to write.** Without arguments it measures every `GET` route without parameters, at the address the application listens on. It only sends requests to this machine, unless you list another host.

It measures when you ask, on one machine. For what production does all day, for a profile of functions, or for simulated users, see [what it doesn't do](#what-it-doesnt-do).

- [What you get](#what-you-get)
- [Installation](#installation)
- [Measuring paths](#measuring-paths): [what a request costs inside](#what-a-request-costs-inside), [allocations](#allocations), [pages behind a login](#pages-behind-a-login)
- [Load tests](#load-tests)
- [Code benchmarks](#code-benchmarks)
- [Saving and comparing](#saving-and-comparing): [in CI](#in-ci)
- [Agents](#agents)
- [Findings](#findings)
- [What can be tested](#what-can-be-tested)
- [Reading the numbers](#reading-the-numbers)
- [Configuration](#configuration)
- [Commands](#commands)
- [In code](#in-code)
- [What it doesn't do](#what-it-doesnt-do)

## What you get

| | |
| --- | --- |
| `bench:run` | Measures paths of the running application: requests a second and latency percentiles |
| Inside figures | With a token, the application tells what each request cost: queries, database time, time on the thread, allocations, and the statements it repeats |
| `bench:load` | Load-tests one path with more and more connections, and tells where the application stops keeping up |
| `bench:code` | Runs pieces of your own code inside the application, with its database and services |
| `--save`, `--compare` | Keeps results under a name, and tells what got faster or slower since. The exit code fails a CI job |
| Findings | Each report says in words what the numbers point at: a likely N+1, a blocked thread, a saturated server |
| MCP tools | An agent measures, changes the code, and measures again |

## Installation

```sh
cargo add benchmark-for-laravel-rust
```

Register the provider in `src/app.rs`:

```rust
Application::configure().with_providers(|providers| {
    providers.add(benchmark::BenchmarkServiceProvider);
})
```

The package counts database queries, so by default it turns on the framework's `database` feature, which your application already uses with a driver. For an application without a database:

```toml
benchmark-for-laravel-rust = { version = "0.3", default-features = false }
```

## Measuring paths

Start the application as a **release build**, then measure it from a second terminal:

```sh
cargo run --release -- serve
cargo run --release -- bench:run / /posts?page=2
```

A debug build is many times slower, and its numbers say little about production.

Without paths, `bench:run` measures the paths of `BENCHMARK_PATHS`, or else every `GET` route without parameters, up to 25. Routes whose path starts with `/_` are left out.

```sh
laravel bench:run --connections 16 --seconds 10
```

Each path is measured for `--seconds` (5 by default) with `--connections` (8 by default) sending requests one after the other, as fast as the application answers.

| Column | Meaning |
| --- | --- |
| Per second | Requests answered a second, over all connections |
| p50 | Half of the requests were faster than this |
| p95, p99 | One in twenty, one in a hundred requests was slower than this |
| Queries, Database, Allocations | What one request cost inside, on average. See below |
| Failed | Requests without an answer, plus answers with a status from 500 |

### What a request costs inside

From outside, a request is one number. Set a token, and the application tells the benchmark what happened inside:

```ini
BENCHMARK_TOKEN=<at least 32 random characters>
```

```sh
openssl rand -hex 32
```

Restart the application. The benchmark now sends the token with each request, and the application answers with what the request cost:

| Figure | Meaning |
| --- | --- |
| Queries | Database queries a request |
| Database | The time the database took a request |
| Time inside | From the first middleware to the answer |
| Time on the thread | How long the request held its thread. The rest it waited: for the database, another service, or its turn |
| Longest poll | The longest the request held its thread without a break. Long ones stall other requests |
| Statements | The statements one request sent, how often, and the line of your code that built each |

The table shows queries and database time; `--json` and the agent tools carry all of it.

A request without the token is not measured and costs one header lookup. Without `BENCHMARK_TOKEN`, the middleware isn't added at all. Whoever knows the token can read these figures, and the SQL of the statements without their values, for requests they send themselves. Keep it out of production unless you measure there.

### Allocations

To see how often and how much a request allocates, wrap the application's allocator in `src/main.rs`:

```rust
#[global_allocator]
static ALLOCATOR: benchmark::Allocator = benchmark::Allocator::system();
```

On top of another allocator, such as mimalloc:

```rust
#[global_allocator]
static ALLOCATOR: benchmark::Allocator<mimalloc::MiMalloc> = benchmark::Allocator::new(mimalloc::MiMalloc);
```

Counting costs one thread-local addition per allocation.

### Pages behind a login

A page behind a login answers a benchmark with a redirect, and the report says so. Send what a signed-in browser sends:

```sh
laravel bench:run /dashboard -H "Cookie: laravel_session=..."
laravel bench:run /api/orders -H "Authorization: Bearer ..."
```

The benchmark never follows redirects.

## Load tests

A load test answers a different question: how much can the application take?

```sh
laravel bench:load /api/version --steps 1,8,32,128
```

For example:

```text
┌─────────────┬───────┬─────────┬─────────┬─────────┬────────┬─────────┐
│ Connections ┆ Req/s ┆ p50     ┆ p95     ┆ p99     ┆ Failed ┆ Inside  │
╞═════════════╪═══════╪═════════╪═════════╪═════════╪════════╪═════════╡
│ 1           ┆ 3141  ┆ 0.30 ms ┆ 0.40 ms ┆ 0.44 ms ┆ 0      ┆ 0.25 ms │
│ 8           ┆ 7792  ┆ 1.02 ms ┆ 1.20 ms ┆ 1.61 ms ┆ 0      ┆ 0.87 ms │
│ 32          ┆ 7943  ┆ 4.03 ms ┆ 5.79 ms ┆ 6.49 ms ┆ 0      ┆ 1.73 ms │
│ 128         ┆ 7737  ┆ 16.4 ms ┆ 27.5 ms ┆ 32.0 ms ┆ 0      ┆ 1.77 ms │
└─────────────┴───────┴─────────┴─────────┴─────────┴────────┴─────────┘
GET /api/version peaks at 7943 requests a second with 32 connections. Beyond that, more connections only wait longer: the 95th percentile goes from 5.79 ms to 27.5 ms at 128 connections.
! GET /api/version: Requests wait before the application handles them: the client sees 16.4 ms, the application works 1.77 ms. The server is saturated at 128 connections.
```

Each step runs for `--seconds` with that many connections. The summary names the peak, the step from which requests fail, and how the slow requests grow past the peak. The command exits with `1` when requests failed.

To test a route that takes a body:

```sh
laravel bench:load /api/orders --method POST \
    -H "Content-Type: application/json" --body '{"product": 7}' --steps 10,50
```

> Anything but `GET` runs for real, once for every request. A load test of a `POST` route creates thousands of rows. Point it at a database you can throw away.

## Code benchmarks

Some questions are smaller than a request: is this query faster with a join? Register the code where the application registers its services:

```rust
use laravel::db;

benchmark::bench("orders.open_count", || async {
    db::query!("SELECT COUNT(*) FROM orders WHERE status = 'open'")
        .scalar::<i64>()
        .await
});

benchmark::bench("orders.report", || async { build_report().await });
```

```sh
laravel bench:code orders
```

The closure returns a `Result`: any future of the application fits, such as a query, a service call, or a function of your own.

The filter matches a part of the name, so `orders` runs both. In the table, and in saved results, they are called `code orders.open_count` and `code orders.report`. To decide between two ways of writing a query, save the first and compare the second:

```sh
laravel bench:code orders.open_count --save join
# rewrite the query, build again
laravel bench:code orders.open_count --compare join
```

The second command prints the table of the run, and under it the comparison. This one is of a run against unchanged code, from a debug build on a laptop:

```text
┌────────────────────────┬────────────────────────────┬────────────────────────────┬──────┐
│ Compared               ┆ p50                        ┆ p95                        ┆      │
╞════════════════════════╪════════════════════════════╪════════════════════════════╪══════╡
│ code orders.open_count ┆ 0.07 ms -> 0.07 ms (+1.5%) ┆ 0.08 ms -> 0.09 ms (+9.9%) ┆ same │
└────────────────────────┴────────────────────────────┴────────────────────────────┴──────┘
0 faster, 0 slower, 1 unchanged (threshold 10%).
```

The code runs inside the application, with its database, cache, and services, again and again for `--seconds` (2 by default). The report has the same columns: runs a second, percentiles, queries, database time, allocations. The first three runs warm up caches and the connection pool and aren't counted.

The work runs many times, so it should leave things as it found them. What it returns in `Ok` is dropped; an error stops the benchmark.

## Saving and comparing

```sh
laravel bench:run --save main
# change something, restart the application
laravel bench:run --compare main
```

For example:

```text
┌──────────────────┬─────────────────────────────┬─────────────────────────────┬────────┐
│ Compared         ┆ p50                         ┆ p95                         ┆        │
╞══════════════════╪═════════════════════════════╪═════════════════════════════╪════════╡
│ GET /posts       ┆ 4.10 ms -> 1.32 ms (-67.8%) ┆ 6.02 ms -> 2.10 ms (-65.1%) ┆ faster │
│ GET /api/version ┆ 1.00 ms -> 0.99 ms (-1.3%)  ┆ 1.15 ms -> 1.18 ms (+2.1%)  ┆ same   │
└──────────────────┴─────────────────────────────┴─────────────────────────────┴────────┘
1 faster, 0 slower, 1 unchanged (threshold 10%).
```

Results are saved as JSON in `storage/benchmark`. `bench:compare before after` compares two saved sets.

A benchmark counts as **slower** when:

- its median (p50) grew by the threshold (10% by default, `--threshold`), or
- its median stayed and its 95th percentile grew by twice the threshold, or
- a request runs more queries than before, or
- requests fail that didn't before.

It counts as **faster** when the median shrank by the threshold and the 95th percentile didn't grow. Differences under 0.05 ms at the median, and under 0.2 ms at the 95th percentile, are treated as noise, whatever the percentage.

### In CI

`bench:run --compare`, `bench:code --compare`, and `bench:compare` exit with `1` when something got slower, which fails a job. Code benchmarks are the steadier choice there: they don't depend on the network stack of a shared runner.

```sh
laravel bench:code --compare main --threshold 25
```

Shared CI machines are noisy. Use a generous threshold, and commit the saved results that were measured on the same kind of machine.

## Agents

With the [MCP package](https://crates.io/crates/mcp-for-laravel-rust) installed, agents such as Claude Code get four tools:

| Tool | Does |
| --- | --- |
| `benchmark_run` | Measures paths, with `save_as` and `compare_with` |
| `benchmark_load` | Load-tests one path in steps |
| `benchmark_code` | Runs code benchmarks, with `save_as` and `compare_with` |
| `benchmark_compare` | Compares two saved sets, or lists what is saved |

That makes optimizing a loop with a check at the end:

1. `benchmark_run` with `save_as: "before"`. The findings name the problem and the line: *One request ran the same statement 20 times (SELECT * FROM comments WHERE post_id = ?, built at src/http/handlers/posts.rs:42:9): a likely N+1.*
2. The agent changes the code and restarts the application.
3. `benchmark_run` with `compare_with: "before"`. The change stays only if the comparison says `faster`.

A caller with a token of its own (`MCP_TOKENS`) needs an ability for these tools: `benchmark.read` for `benchmark_compare`; `benchmark.run` for `benchmark_run`, `benchmark_load`, `benchmark_code`. The owner of `MCP_TOKEN` and `mcp:serve` at the terminal may call them all. One caller may call each of `benchmark_run`, `benchmark_load`, and `benchmark_code` 6 times a minute.

The package ships an [agent skill](https://agentskills.io) that teaches this loop. `laravel mcp:install` writes it to `.agents/skills`.

Agents are kept on a short lead:

- The tools are offered while `APP_DEBUG` is on. `BENCHMARK_AGENT_TOOLS=true` or `false` decides otherwise.
- They only send `GET` requests.
- One call measures for 40 seconds in total at most, with 200 connections at most.
- Like the commands, they only reach [what can be tested](#what-can-be-tested).

## Findings

| Finding | Shown when |
| --- | --- |
| A likely N+1 | One request ran the same statement 5 times or more. Names the statement and the line that built it |
| Many queries | A request runs 15 queries or more |
| The database dominates | The database takes 60% or more of a request |
| A blocked thread | A request held its thread for 5 ms or more without a break |
| CPU-bound | A request of 5 ms or more spends 80% of it computing |
| Many allocations | A request allocates 5,000 times or more |
| Saturated | Clients wait three times longer than the application works |
| A long tail | The 99th percentile is 8 times the median, and 20 ms or more |
| Large answers | An answer is 512 KiB or more |
| Failures | Requests got no answer, or a 5xx |
| Throttled | Answers with 429: the rate limiter is what is being measured |
| Redirects, 4xx | Every answer was one: the page behind it wasn't measured |
| Debug build | The application isn't a release build |

The findings that look inside need `BENCHMARK_TOKEN`.

## What can be tested

A load test sends as many requests as it can. Pointed at somebody else's server, that is an attack. So:

- **Only this machine by default.** The target is the address the application listens on, or `BENCHMARK_URL`, and it must resolve to this machine.
- **Other hosts by name only.** To test your staging server, list it: `BENCHMARK_HOSTS=staging.example.com`. Only list hosts that are yours.
- **No way out.** A path can't lead to another host, redirects aren't followed, and the name of a local target is resolved once and pinned, so it can't come to mean another machine during the test.
- **Limits.** 1,000 connections and 300 seconds a measurement at most.

## Reading the numbers

- **Measure release builds.** `cargo run --release -- serve`.
- **Same machine, shared CPU.** The benchmark and the application compete for the same cores, so the peak is lower than on a server of its own. Comparisons before and after stay fair, because both runs share the handicap.
- **Closed loop.** Each connection waits for its answer before it sends the next request. A slow application is therefore asked less, and the percentiles of an overloaded step understate what real users, who don't wait their turn, would see. Read the step where throughput peaks, not the ones beyond.
- **Inside figures are averages**, the percentiles are not. A path with a few very slow requests has a low median and a high average.
- **Noise.** Run for longer (`--seconds 20`) before trusting a difference of a few percent. A path whose slow requests vary a lot from run to run has a problem worth fixing first; the long-tail finding points at it.
- **The first request isn't counted.** It warms up the connection and brings back the statements.

## Configuration

| Variable | Default | |
| --- | --- | --- |
| `BENCHMARK_URL` | The address the server listens on | Where the running application answers |
| `BENCHMARK_HOSTS` | | Hosts that may be tested besides this machine, separated by commas |
| `BENCHMARK_TOKEN` | | At least 32 characters. Unlocks what a request costs inside |
| `BENCHMARK_PATHS` | Every `GET` route without parameters | The paths `bench:run` measures when it is given none, separated by commas |
| `BENCHMARK_CONNECTIONS` | `8` | Connections that send requests at once |
| `BENCHMARK_SECONDS` | `5` | Seconds each path or step is measured |
| `BENCHMARK_STORAGE` | `storage/benchmark` | Where saved results are kept |
| `BENCHMARK_AGENT_TOOLS` | On while `APP_DEBUG` is on | Whether agents may run benchmarks |

## Commands

| Command | |
| --- | --- |
| `bench:run [paths]` | `--connections`, `--seconds`, `-H/--header`, `--save`, `--compare`, `--threshold`, `--json` |
| `bench:load <path>` | `--steps`, `--seconds`, `--method`, `--body`, `-H/--header`, `--json` |
| `bench:code [filter]` | `--seconds`, `--save`, `--compare`, `--threshold`, `--json` |
| `bench:compare <before> <after>` | `--threshold`, `--json` |

Exit codes: `0` fine, `1` something got slower or requests failed in a load test, `2` the benchmark couldn't run.

## In code

```rust
use benchmark::Options;

let reports = benchmark::run(&["/".to_owned()], &Options::configured()).await?;
let test = benchmark::load_test("/posts", &[10, 50, 100], &Options::configured()).await?;
let code = benchmark::run_code("posts", 2).await?;

benchmark::save("main", &reports)?;
let comparison = benchmark::compare(&benchmark::saved("main")?.reports, &reports, 10.0);
```

These return `Result<_, String>`. A `Report` carries what the table shows and more: `reports[0].latency.p50` in milliseconds, `reports[0].inside` with the queries and the database time of one request, and `reports[0].findings` as sentences. `comparison.regressed` is `true` when something got slower, and `comparison.summary` reads `1 faster, 0 slower, 1 unchanged (threshold 10%).`

## What it doesn't do

- **It doesn't replace monitoring.** It measures when asked, on a machine you choose. For what production does all day, see [Monitor for Laravel Rust](https://crates.io/crates/monitor-for-laravel-rust).
- **It doesn't profile functions.** It tells which request and which statement; for which function, use a profiler such as `cargo flamegraph`.
- **It doesn't simulate users.** No scenarios, no think time, no ramp-up over hours. One path, as fast as it goes.
- **It doesn't send from several machines.** The load one machine can produce is the limit.
- **It doesn't measure micro-benchmarks to the nanosecond.** For a hot loop, use `criterion` or `divan`.

## License

MIT. See [LICENSE.md](LICENSE.md).
