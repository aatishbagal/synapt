//! Usage-aware ranking ("frecency": frequency plus recency).
//!
//! Opening a file or launching an app records one row per (kind, key). In the
//! optional blended ranking mode, those rows nudge results within the order the
//! search engine already produced. Blending only reorders; it never adds or
//! removes a result, and relevance stays dominant.
//!
//! The constants and why:
//! - [`HALF_LIFE_DAYS`] = 14. A use counts half as much after two weeks, so a
//!   folder used twice today beats one used fifty times two months ago, while
//!   habits from the last few weeks still count. zoxide's buckets (hour, day,
//!   week) are a stepwise version of the same idea; a smooth decay avoids sudden
//!   rank flips at bucket edges.
//! - Frequency is `ln(1 + opens)`: the tenth open adds far less than the
//!   second, so one heavily used item cannot crowd out everything else.
//! - The usage score is squashed to `0..1` with `s / (s + SATURATION)` and
//!   multiplied by [`MAX_BOOST`] = 0.12. The engine's relevance tiers are 1.0
//!   (name prefix), 0.8 (full-text), 0.65 (substring) and at most 0.6 (fuzzy);
//!   the smallest gap between tiers is 0.15. A boost below that gap can reorder
//!   results inside a tier but can never lift a weaker tier above a stronger
//!   one, so a strong match that was never opened always beats a weak match
//!   that was opened often.
//! - Ties are broken by name, then path, so equal scores order the same way on
//!   every search.

use std::collections::HashMap;

use crate::search::engine::{ResultType, SearchResult};

/// Settings key for the ranking mode.
pub const RANKING_MODE_KEY: &str = "ranking_mode";

/// Days after which one use counts half as much.
pub const HALF_LIFE_DAYS: f64 = 14.0;

/// Largest score a result can gain from usage. Kept below the smallest gap
/// between the engine's relevance tiers (0.15).
pub const MAX_BOOST: f64 = 0.12;

/// Usage score at which half of [`MAX_BOOST`] is reached.
pub const SATURATION: f64 = 1.0;

const SECONDS_PER_DAY: f64 = 86_400.0;

/// How results are ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RankingMode {
    /// The engine's order, unchanged.
    Relevance,
    /// The engine's order nudged by how often and how recently items were opened.
    Blended,
}

/// Parse the stored `ranking_mode` value. Anything but "blended" is relevance.
pub fn parse_ranking_mode(value: Option<&str>) -> RankingMode {
    match value {
        Some("blended") => RankingMode::Blended,
        _ => RankingMode::Relevance,
    }
}

/// Whether a value is one the `ranking_mode` setting accepts.
pub fn is_valid_ranking_value(value: &str) -> bool {
    matches!(value, "relevance" | "blended")
}

/// What was used: a file or folder path, or an app's source path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageKind {
    /// A local file or folder, keyed by path.
    File,
    /// An installed app, keyed by its source path.
    App,
}

impl UsageKind {
    /// The value stored in the `kind` column.
    pub fn as_str(self) -> &'static str {
        match self {
            UsageKind::File => "file",
            UsageKind::App => "app",
        }
    }

    /// Parse a stored `kind` value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "file" => Some(UsageKind::File),
            "app" => Some(UsageKind::App),
            _ => None,
        }
    }
}

/// One usage row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// How many times the item was opened.
    pub open_count: i64,
    /// When it was last opened, in Unix seconds.
    pub last_opened: i64,
}

/// Usage score of one item at time `now` (Unix seconds).
pub fn usage_score(usage: &Usage, now: i64) -> f64 {
    if usage.open_count <= 0 {
        return 0.0;
    }
    let age_days = ((now - usage.last_opened).max(0) as f64) / SECONDS_PER_DAY;
    let frequency = (1.0 + usage.open_count as f64).ln();
    frequency * 0.5_f64.powf(age_days / HALF_LIFE_DAYS)
}

/// The boost a usage score adds to relevance, in `0..MAX_BOOST`.
pub fn boost(score: f64) -> f64 {
    if score <= 0.0 || !score.is_finite() {
        return 0.0;
    }
    MAX_BOOST * score / (score + SATURATION)
}

/// The usage key of a local result.
pub fn key_of(result: &SearchResult) -> (UsageKind, String) {
    match result.result_type {
        ResultType::App => (UsageKind::App, result.path.clone()),
        ResultType::File => (UsageKind::File, result.path.clone()),
    }
}

/// Reorder results using usage. Apps stay above files, as the engine orders
/// them; within each group results sort by relevance plus boost, then by name
/// and path. The result set is unchanged: same items, same count, same scores.
pub fn blend(
    mut results: Vec<SearchResult>,
    usage: &HashMap<(UsageKind, String), Usage>,
    now: i64,
) -> Vec<SearchResult> {
    let mut keyed: Vec<(f64, String, SearchResult)> = results
        .drain(..)
        .map(|r| {
            let bonus = usage.get(&key_of(&r)).map(|u| boost(usage_score(u, now))).unwrap_or(0.0);
            (r.score + bonus, r.name.to_lowercase(), r)
        })
        .collect();
    keyed.sort_by(|a, b| {
        let group = |r: &SearchResult| match r.result_type {
            ResultType::App => 0,
            ResultType::File => 1,
        };
        group(&a.2)
            .cmp(&group(&b.2))
            .then(b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.1.cmp(&b.1))
            .then(a.2.path.cmp(&b.2.path))
    });
    keyed.into_iter().map(|(_, _, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::engine::ResultSource;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn file(name: &str, score: f64) -> SearchResult {
        SearchResult {
            name: name.to_string(),
            path: format!("/x/{name}"),
            exec: None,
            result_type: ResultType::File,
            source: ResultSource::LocalFile,
            score,
            icon_path: None,
        }
    }

    fn app(name: &str) -> SearchResult {
        SearchResult {
            name: name.to_string(),
            path: format!("/Applications/{name}.app"),
            exec: Some(format!("/Applications/{name}.app")),
            result_type: ResultType::App,
            source: ResultSource::LocalApp,
            score: 1.0,
            icon_path: None,
        }
    }

    fn used(
        map: &mut HashMap<(UsageKind, String), Usage>,
        r: &SearchResult,
        count: i64,
        days_ago: i64,
    ) {
        map.insert(key_of(r), Usage { open_count: count, last_opened: NOW - days_ago * DAY });
    }

    fn names(results: &[SearchResult]) -> Vec<&str> {
        results.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn modes_parse() {
        assert_eq!(parse_ranking_mode(None), RankingMode::Relevance);
        assert_eq!(parse_ranking_mode(Some("relevance")), RankingMode::Relevance);
        assert_eq!(parse_ranking_mode(Some("blended")), RankingMode::Blended);
        assert_eq!(parse_ranking_mode(Some("Blended")), RankingMode::Relevance);
        assert!(is_valid_ranking_value("blended"));
        assert!(!is_valid_ranking_value("frecency"));
    }

    #[test]
    fn boost_stays_below_the_smallest_tier_gap() {
        let huge = Usage { open_count: 1_000_000, last_opened: NOW };
        assert!(boost(usage_score(&huge, NOW)) < 0.15);
        assert_eq!(boost(0.0), 0.0);
        assert_eq!(boost(f64::NAN), 0.0);
    }

    #[test]
    fn strong_never_opened_beats_weak_opened_often() {
        let strong = file("budget.xlsx", 0.8);
        let weak = file("old-budget-notes.txt", 0.65);
        let mut usage = HashMap::new();
        used(&mut usage, &weak, 500, 0);
        let out = blend(vec![weak.clone(), strong.clone()], &usage, NOW);
        assert_eq!(names(&out), vec!["budget.xlsx", "old-budget-notes.txt"]);
    }

    #[test]
    fn near_equal_relevance_is_decided_by_usage() {
        let a = file("report-a.pdf", 1.0);
        let b = file("report-b.pdf", 1.0);
        let c = file("report-c.pdf", 1.0);
        let mut usage = HashMap::new();
        used(&mut usage, &c, 3, 1);
        used(&mut usage, &b, 20, 2);
        let out = blend(vec![a, b, c], &usage, NOW);
        assert_eq!(names(&out), vec!["report-b.pdf", "report-c.pdf", "report-a.pdf"]);
    }

    #[test]
    fn old_heavy_use_loses_to_recent_light_use() {
        let old = file("thesis-draft.docx", 1.0);
        let fresh = file("thesis-final.docx", 1.0);
        let mut usage = HashMap::new();
        used(&mut usage, &old, 50, 90);
        used(&mut usage, &fresh, 2, 0);
        let out = blend(vec![old, fresh], &usage, NOW);
        assert_eq!(names(&out), vec!["thesis-final.docx", "thesis-draft.docx"]);
    }

    #[test]
    fn favourite_app_goes_first_on_a_prefix() {
        let results = vec![app("Safari"), app("Sandbox Tool"), app("Sasquatch"), file("sa.txt", 1.0)];
        let mut usage = HashMap::new();
        used(&mut usage, &results[2], 40, 0);
        let out = blend(results, &usage, NOW);
        assert_eq!(names(&out), vec!["Sasquatch", "Safari", "Sandbox Tool", "sa.txt"]);
    }

    #[test]
    fn heavily_used_file_never_rises_above_apps() {
        let results = vec![app("Notes"), file("notes.md", 1.0)];
        let mut usage = HashMap::new();
        used(&mut usage, &results[1], 999, 0);
        let out = blend(results, &usage, NOW);
        assert_eq!(names(&out), vec!["Notes", "notes.md"]);
    }

    #[test]
    fn equal_scores_order_deterministically() {
        let make = || vec![file("b", 1.0), file("A", 1.0), file("c", 1.0), file("a", 1.0)];
        let first = blend(make(), &HashMap::new(), NOW);
        let mut reversed = make();
        reversed.reverse();
        let second = blend(reversed, &HashMap::new(), NOW);
        let paths = |r: &[SearchResult]| r.iter().map(|x| x.path.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&first), paths(&second));
        assert_eq!(names(&first), vec!["A", "a", "b", "c"]);
    }

    #[test]
    fn blending_only_reorders() {
        let input: Vec<SearchResult> =
            (0..40).map(|i| file(&format!("f{i}"), 0.5 + (i % 4) as f64 * 0.1)).collect();
        let mut usage = HashMap::new();
        for r in input.iter().step_by(3) {
            used(&mut usage, r, 7, 3);
        }
        let out = blend(input.clone(), &usage, NOW);
        assert_eq!(out.len(), input.len());
        let mut a: Vec<_> = input.iter().map(|r| (r.path.clone(), r.score.to_bits())).collect();
        let mut b: Vec<_> = out.iter().map(|r| (r.path.clone(), r.score.to_bits())).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn usage_kinds_round_trip() {
        for kind in [UsageKind::File, UsageKind::App] {
            assert_eq!(UsageKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(UsageKind::parse("dir"), None);
    }
}
