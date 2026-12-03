//! What one piece of work cost inside the application: time on its thread, database queries,
//! and allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

static COUNTS_ALLOCATIONS: AtomicBool = AtomicBool::new(false);

thread_local! {
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

tokio::task_local! {
    static CURRENT: Arc<Queries>;
}

/// A global allocator that counts allocations, so that benchmarks show how often and how much
/// each request and each code benchmark allocates.
///
/// Wrap the application's allocator in `src/main.rs`:
///
/// ```
/// #[global_allocator]
/// static ALLOCATOR: benchmark::Allocator = benchmark::Allocator::system();
/// ```
///
/// To keep another allocator underneath, such as mimalloc, use `benchmark::Allocator::new(MiMalloc)`.
/// Counting costs one thread-local addition per allocation.
pub struct Allocator<A = System> {
    inner: A,
}

impl Allocator<System> {
    /// Counts on top of the system allocator.
    pub const fn system() -> Self {
        Self { inner: System }
    }
}

impl<A> Allocator<A> {
    /// Counts on top of another allocator.
    pub const fn new(inner: A) -> Self {
        Self { inner }
    }
}

// SAFETY: every method forwards to the inner allocator with the arguments it was given, and
// counting touches only a thread-local `Cell`, which never allocates.
unsafe impl<A: GlobalAlloc> GlobalAlloc for Allocator<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { self.inner.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { self.inner.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        unsafe { self.inner.realloc(pointer, layout, new_size) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { self.inner.dealloc(pointer, layout) }
    }
}

fn count(bytes: usize) {
    if !COUNTS_ALLOCATIONS.load(Ordering::Relaxed) {
        COUNTS_ALLOCATIONS.store(true, Ordering::Relaxed);
    }

    let _ = ALLOCATED.try_with(|allocated| {
        let (times, total) = allocated.get();
        allocated.set((times + 1, total + bytes as u64));
    });
}

fn allocated_on_this_thread() -> Option<(u64, u64)> {
    COUNTS_ALLOCATIONS
        .load(Ordering::Relaxed)
        .then(|| ALLOCATED.try_with(Cell::get).unwrap_or_default())
}

/// What one request, or one run of a code benchmark, cost inside the application.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Cost {
    /// From start to end, in microseconds.
    pub(crate) took: u64,
    /// The time the work held its thread, in microseconds. The rest it waited: for the database,
    /// another service, or its turn.
    pub(crate) busy: u64,
    /// The longest the work held its thread without a break, in microseconds.
    pub(crate) longest_poll: u64,
    pub(crate) queries: u64,
    /// The time the database took, in microseconds.
    pub(crate) database: u64,
    /// How often and how many bytes the work allocated, when [`Allocator`] is installed.
    pub(crate) allocations: Option<(u64, u64)>,
}

/// A statement the work sent to the database, counted over one request or run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Statement {
    /// The SQL as sent, without bound values, shortened to 300 characters.
    pub sql: String,
    /// Where the application built the query, such as `src/http/handlers/posts.rs:42`.
    pub location: String,
    /// How often the statement ran in one request.
    pub times: u64,
    /// The time the database took for all of them, in milliseconds.
    pub ms: f64,
}

/// For each statement and the place it was built at: how often it ran, and for how many nanoseconds.
type Counted = HashMap<(String, String), (u64, u64)>;

#[derive(Default)]
struct Queries {
    count: AtomicU64,
    nanoseconds: AtomicU64,
    statements: Option<Mutex<Counted>>,
}

/// Counts a query for the work that is running. This is the listener the provider registers.
#[cfg(feature = "database")]
pub(crate) fn record_query(query: &laravel::db::QueryInfo) {
    let _ = CURRENT.try_with(|queries| {
        let nanoseconds = u64::try_from(query.elapsed.as_nanos()).unwrap_or(u64::MAX);
        queries.count.fetch_add(1, Ordering::Relaxed);
        queries
            .nanoseconds
            .fetch_add(nanoseconds, Ordering::Relaxed);

        if let Some(statements) = &queries.statements {
            let mut statements = statements
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let key = (query.sql.clone(), query.location.to_string());
            let (times, total) = statements.entry(key).or_default();
            *times += 1;
            *total += nanoseconds;
        }
    });
}

/// Runs the work and tells what it cost. With `detailed`, the statements it sent are listed
/// too, most expensive first.
pub(crate) async fn measure<F: Future>(
    work: F,
    detailed: bool,
) -> (F::Output, Cost, Vec<Statement>) {
    let queries = Arc::new(Queries {
        statements: detailed.then(Mutex::default),
        ..Queries::default()
    });
    let started = Instant::now();

    let (output, mut cost) = Measured::new(CURRENT.scope(Arc::clone(&queries), work)).await;

    cost.took = micros(started.elapsed());
    cost.queries = queries.count.load(Ordering::Relaxed);
    cost.database = queries.nanoseconds.load(Ordering::Relaxed) / 1000;

    let mut statements: Vec<Statement> = queries
        .statements
        .as_ref()
        .map(|statements| {
            statements
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .map(|((sql, location), (times, nanoseconds))| Statement {
                    sql: shortened(sql),
                    location: location.clone(),
                    times: *times,
                    ms: *nanoseconds as f64 / 1_000_000.0,
                })
                .collect()
        })
        .unwrap_or_default();
    statements.sort_by(|a, b| b.times.cmp(&a.times).then(b.ms.total_cmp(&a.ms)));
    statements.truncate(8);

    (output, cost, statements)
}

fn shortened(sql: &str) -> String {
    let sql = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match sql.char_indices().nth(300) {
        Some((end, _)) => format!("{}…", &sql[..end]),
        None => sql,
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// A future that measures each of its polls: a poll is the time the future holds its thread.
struct Measured<F> {
    future: Pin<Box<F>>,
    busy: Duration,
    longest_poll: Duration,
    allocations: Option<(u64, u64)>,
}

impl<F: Future> Measured<F> {
    fn new(future: F) -> Self {
        Self {
            future: Box::pin(future),
            busy: Duration::ZERO,
            longest_poll: Duration::ZERO,
            allocations: None,
        }
    }
}

impl<F: Future> Future for Measured<F> {
    type Output = (F::Output, Cost);

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let before = allocated_on_this_thread();
        let started = Instant::now();

        let polled = self.future.as_mut().poll(context);

        let elapsed = started.elapsed();
        self.busy += elapsed;
        self.longest_poll = self.longest_poll.max(elapsed);

        if let (Some(before), Some(after)) = (before, allocated_on_this_thread()) {
            let (times, bytes) = self.allocations.unwrap_or_default();
            self.allocations = Some((times + (after.0 - before.0), bytes + (after.1 - before.1)));
        }

        polled.map(|output| {
            let cost = Cost {
                busy: micros(self.busy),
                longest_poll: micros(self.longest_poll),
                allocations: self.allocations,
                ..Cost::default()
            };

            (output, cost)
        })
    }
}

impl Cost {
    /// The cost as the value of the answer's `x-benchmark-server` header.
    pub(crate) fn to_header(self) -> String {
        let mut header = format!(
            "took={};busy={};poll={};queries={};db={};build={}",
            self.took,
            self.busy,
            self.longest_poll,
            self.queries,
            self.database,
            build()
        );
        if let Some((times, bytes)) = self.allocations {
            header.push_str(&format!(";allocs={times};bytes={bytes}"));
        }
        header
    }

    /// Reads the header back. `None` when it isn't one of ours.
    pub(crate) fn from_header(header: &str) -> Option<(Self, bool)> {
        let mut cost = Self::default();
        let mut allocations = (None, None);
        let mut is_debug = false;
        let mut seen = false;

        for part in header.split(';') {
            let (name, value) = part.split_once('=')?;
            if name == "build" {
                is_debug = value == "debug";
                continue;
            }
            let value: u64 = value.parse().ok()?;
            match name {
                "took" => {
                    cost.took = value;
                    seen = true;
                }
                "busy" => cost.busy = value,
                "poll" => cost.longest_poll = value,
                "queries" => cost.queries = value,
                "db" => cost.database = value,
                "allocs" => allocations.0 = Some(value),
                "bytes" => allocations.1 = Some(value),
                _ => {}
            }
        }
        if let (Some(times), Some(bytes)) = allocations {
            cost.allocations = Some((times, bytes));
        }

        seen.then_some((cost, is_debug))
    }
}

/// Whether this build is one whose numbers mean little: `debug` or `release`.
pub(crate) fn build() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cost_survives_its_header() {
        let cost = Cost {
            took: 1200,
            busy: 300,
            longest_poll: 90,
            queries: 4,
            database: 700,
            allocations: Some((52, 4096)),
        };

        let (read, _) = Cost::from_header(&cost.to_header()).unwrap();

        assert_eq!(read, cost);
        assert!(Cost::from_header("something else").is_none());
        assert!(Cost::from_header("busy=1").is_none());
    }

    #[tokio::test]
    async fn work_is_measured() {
        let (output, cost, statements) = measure(
            async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                7
            },
            true,
        )
        .await;

        assert_eq!(output, 7);
        assert!(cost.took >= 5000);
        assert!(cost.busy < cost.took);
        assert_eq!(cost.queries, 0);
        assert!(statements.is_empty());
    }

    #[test]
    fn long_statements_are_shortened() {
        let sql = format!("select  *\n from posts where {}", "x".repeat(400));

        let short = shortened(&sql);

        assert!(short.starts_with("select * from posts"));
        assert_eq!(short.chars().count(), 301);
    }
}
