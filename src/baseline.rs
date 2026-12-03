//! Saved results, and what changed since.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::report::Report;

/// Results saved under a name, to compare later results against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub name: String,
    /// When it was saved, in seconds since 1970.
    pub saved_at: u64,
    pub reports: Vec<Report>,
}

/// What changed between two sets of results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    pub changes: Vec<Change>,
    /// Whether anything got slower, started to fail, or runs more queries.
    pub regressed: bool,
    /// The comparison in a sentence.
    pub summary: String,
}

/// How one benchmark changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub name: String,
    pub verdict: Verdict,
    /// The median, in milliseconds.
    pub p50: Option<Moved>,
    /// The 95th percentile, in milliseconds.
    pub p95: Option<Moved>,
    /// Requests a second.
    pub per_second: Option<Moved>,
    /// Queries a request, when both were measured inside the application.
    pub queries: Option<Moved>,
    /// Why the verdict is what it is, when the timings alone don't say.
    pub notes: Vec<String>,
}

/// A number before and after, and its change in percent. For timings, negative is faster.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub before: f64,
    pub after: f64,
    pub percent: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Faster,
    Slower,
    Same,
    /// Measured now, but not before.
    New,
    /// Measured before, but not now.
    Gone,
}

impl Verdict {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Faster => "faster",
            Self::Slower => "slower",
            Self::Same => "same",
            Self::New => "new",
            Self::Gone => "gone",
        }
    }
}

/// Differences below these are noise on any machine, whatever the percentage.
const SMALLEST_P50_DIFFERENCE_MS: f64 = 0.05;
const SMALLEST_P95_DIFFERENCE_MS: f64 = 0.2;

/// Compares results with earlier ones. `threshold` is the change of the median, in percent,
/// from which a benchmark counts as faster or slower; the 95th percentile, which jumps around
/// more, has to change by twice as much.
pub fn compare(before: &[Report], after: &[Report], threshold: f64) -> Comparison {
    let mut changes: Vec<Change> = after
        .iter()
        .map(
            |now| match before.iter().find(|earlier| earlier.name == now.name) {
                Some(earlier) => change_of(earlier, now, threshold),
                None => Change {
                    name: now.name.clone(),
                    verdict: Verdict::New,
                    p50: None,
                    p95: None,
                    per_second: None,
                    queries: None,
                    notes: Vec::new(),
                },
            },
        )
        .collect();
    changes.extend(
        before
            .iter()
            .filter(|earlier| after.iter().all(|now| now.name != earlier.name))
            .map(|earlier| Change {
                name: earlier.name.clone(),
                verdict: Verdict::Gone,
                p50: None,
                p95: None,
                per_second: None,
                queries: None,
                notes: Vec::new(),
            }),
    );

    let count = |verdict: Verdict| {
        changes
            .iter()
            .filter(|change| change.verdict == verdict)
            .count()
    };
    let (faster, slower, same) = (
        count(Verdict::Faster),
        count(Verdict::Slower),
        count(Verdict::Same),
    );

    Comparison {
        regressed: slower > 0,
        summary: format!(
            "{faster} faster, {slower} slower, {same} unchanged (threshold {threshold}%)."
        ),
        changes,
    }
}

fn change_of(before: &Report, after: &Report, threshold: f64) -> Change {
    let percent = |earlier: f64, now: f64| {
        if earlier > 0.0 {
            ((now - earlier) / earlier * 1000.0).round() / 10.0
        } else {
            0.0
        }
    };
    let moved_from = |earlier: f64, now: f64| Moved {
        before: earlier,
        after: now,
        percent: percent(earlier, now),
    };
    let p50 = moved_from(before.latency.p50, after.latency.p50);
    let p95 = moved_from(before.latency.p95, after.latency.p95);
    let queries = before
        .inside
        .zip(after.inside)
        .map(|(earlier, now)| moved_from(earlier.queries, now.queries));

    let mut notes = Vec::new();
    if before.failed == 0 && after.failed > 0 {
        notes.push(format!(
            "{} requests fail now, none did before.",
            after.failed
        ));
    }
    if let Some(queries) = queries
        && queries.after - queries.before >= 0.5
    {
        notes.push(format!(
            "A request runs {} queries now, {} before.",
            queries.after, queries.before
        ));
    }
    if before.connections != after.connections {
        notes.push(format!(
            "Measured with {} connections now, {} before: the timings aren't comparable.",
            after.connections, before.connections
        ));
    }

    let moved = |change: Moved, by: f64, least: f64| {
        if (change.after - change.before).abs() < least {
            0
        } else if change.percent >= by {
            1
        } else if change.percent <= -by {
            -1
        } else {
            0
        }
    };
    let median = moved(p50, threshold, SMALLEST_P50_DIFFERENCE_MS);
    let tail = moved(p95, 2.0 * threshold, SMALLEST_P95_DIFFERENCE_MS);
    let got_worse = notes.iter().any(|note| !note.contains("comparable"));

    if median < 0 && tail > 0 {
        notes.push(
            "The usual request got faster, the slow ones slower: measure for longer before trusting either."
                .to_owned(),
        );
    }

    let verdict = if median > 0 || (median == 0 && tail > 0) || got_worse {
        Verdict::Slower
    } else if median < 0 && tail <= 0 {
        Verdict::Faster
    } else {
        Verdict::Same
    };

    Change {
        name: after.name.clone(),
        verdict,
        p50: Some(p50),
        p95: Some(p95),
        per_second: Some(moved_from(before.per_second, after.per_second)),
        queries,
        notes,
    }
}

/// Whether results can be saved under the name: letters, digits, `_`, `-`, and `.`, 64
/// characters at most, and no dot at the start. Anything else could name a file elsewhere.
fn is_a_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
}

fn file_of(directory: &Path, name: &str) -> Result<PathBuf, String> {
    if !is_a_name(name) {
        return Err(format!(
            "`{name}` can't name saved results: use letters, digits, `_`, `-`, and `.`, and 64 characters at most."
        ));
    }

    Ok(directory.join(format!("{name}.json")))
}

/// Saves results under a name, replacing what was saved under it before.
pub(crate) fn save(directory: &Path, name: &str, reports: &[Report]) -> Result<PathBuf, String> {
    let file = file_of(directory, name)?;
    let baseline = Baseline {
        name: name.to_owned(),
        saved_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
        reports: reports.to_vec(),
    };
    let json = serde_json::to_string_pretty(&baseline).map_err(|error| error.to_string())?;

    std::fs::create_dir_all(directory)
        .and_then(|()| std::fs::write(&file, json))
        .map_err(|error| {
            format!(
                "The results couldn't be saved to {}: {error}.",
                file.display()
            )
        })?;

    Ok(file)
}

/// The results saved under a name.
pub(crate) fn load(directory: &Path, name: &str) -> Result<Baseline, String> {
    let file = file_of(directory, name)?;
    let json = std::fs::read_to_string(&file).map_err(|_| {
        let saved = names(directory);
        if saved.is_empty() {
            format!("No results are saved as `{name}`. Save some first, with `--save {name}`.")
        } else {
            format!(
                "No results are saved as `{name}`. Saved are: {}.",
                saved.join(", ")
            )
        }
    })?;

    serde_json::from_str(&json)
        .map_err(|error| format!("{} can't be read: {error}.", file.display()))
}

/// The names results are saved under.
pub(crate) fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry
                .file_name()
                .to_str()?
                .strip_suffix(".json")?
                .to_owned();
            is_a_name(&name).then_some(name)
        })
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::report::{Inside, Latency};

    fn report(name: &str, p50: f64, p95: f64, queries: f64) -> Report {
        Report {
            name: name.to_owned(),
            connections: 8,
            seconds: 5.0,
            requests: 1000,
            per_second: 200.0,
            latency: Latency {
                p50,
                p95,
                ..Latency::default()
            },
            statuses: BTreeMap::new(),
            failed: 0,
            error: None,
            bytes: 0,
            inside: Some(Inside {
                queries,
                ..Inside::default()
            }),
            statements: Vec::new(),
            findings: Vec::new(),
        }
    }

    #[test]
    fn changes_past_the_threshold_are_faster_or_slower() {
        let before = [
            report("GET /a", 10.0, 20.0, 2.0),
            report("GET /b", 10.0, 20.0, 2.0),
            report("GET /c", 10.0, 20.0, 2.0),
            report("GET /gone", 1.0, 2.0, 0.0),
        ];
        let after = [
            report("GET /a", 7.0, 15.0, 2.0),
            report("GET /b", 12.0, 21.0, 2.0),
            report("GET /c", 10.4, 20.5, 2.0),
            report("GET /new", 1.0, 2.0, 0.0),
        ];

        let comparison = compare(&before, &after, 10.0);
        let verdicts: Vec<_> = comparison
            .changes
            .iter()
            .map(|change| change.verdict)
            .collect();

        assert_eq!(
            verdicts,
            [
                Verdict::Faster,
                Verdict::Slower,
                Verdict::Same,
                Verdict::New,
                Verdict::Gone
            ]
        );
        assert!(comparison.regressed);
        assert_eq!(
            comparison.changes[0].p50,
            Some(Moved {
                before: 10.0,
                after: 7.0,
                percent: -30.0
            })
        );
        assert_eq!(
            comparison.summary,
            "1 faster, 1 slower, 1 unchanged (threshold 10%)."
        );
    }

    #[test]
    fn noise_and_more_queries_are_told_apart() {
        let tiny = compare(
            &[report("x", 0.10, 0.2, 1.0)],
            &[report("x", 0.13, 0.3, 1.0)],
            10.0,
        );
        let queries = compare(
            &[report("x", 10.0, 20.0, 1.0)],
            &[report("x", 10.0, 20.0, 6.0)],
            10.0,
        );
        let tail = compare(
            &[report("x", 10.0, 20.0, 1.0)],
            &[report("x", 10.0, 30.0, 1.0)],
            10.0,
        );

        assert_eq!(tiny.changes[0].verdict, Verdict::Same);
        assert_eq!(queries.changes[0].verdict, Verdict::Slower);
        assert!(queries.changes[0].notes[0].contains("6 queries"));
        assert_eq!(tail.changes[0].verdict, Verdict::Slower);

        let mixed = compare(
            &[report("x", 10.0, 20.0, 1.0)],
            &[report("x", 7.0, 30.0, 1.0)],
            10.0,
        );
        assert_eq!(mixed.changes[0].verdict, Verdict::Same);
        assert!(mixed.changes[0].notes[0].contains("measure for longer"));
    }

    #[test]
    fn results_are_saved_and_read_back_by_name() {
        let directory =
            std::env::temp_dir().join(format!("benchmark-baseline-{}", std::process::id()));
        let reports = [report("GET /a", 1.0, 2.0, 0.0)];

        save(&directory, "main", &reports).unwrap();
        let baseline = load(&directory, "main").unwrap();

        assert_eq!(baseline.reports, reports);
        assert_eq!(names(&directory), ["main"]);
        assert!(
            load(&directory, "other")
                .unwrap_err()
                .contains("Saved are: main")
        );
        for name in ["../main", "a/b", ".hidden", "", "with space"] {
            assert!(save(&directory, name, &reports).is_err(), "{name}");
            assert!(load(&directory, name).is_err(), "{name}");
        }

        let _ = std::fs::remove_dir_all(&directory);
    }
}
