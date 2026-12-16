//! Snapshot diffing shared by the GitHub and GitLab providers. Owned by stream S3.

use pabrica_core::{
    CheckRollup, EntityRef, EventKind, IntegrationEvent, Mergeable, PrSnapshot, PrState,
    ReviewDecision,
};
use regex::Regex;

/// The default `test_check_pattern`: a failed check whose name matches is a test failure.
pub fn default_test_pattern() -> Regex {
    Regex::new("(?i)test").expect("constant regex")
}

/// Approved, green, mergeable and not a draft.
pub fn is_merge_ready(s: &PrSnapshot) -> bool {
    s.state == PrState::Open
        && !s.draft
        && s.review == ReviewDecision::Approved
        && s.checks == CheckRollup::Success
        && s.mergeable == Mergeable::Mergeable
}

/// Splits failed check names into (tests, other CI).
pub fn split_failures(failed: &[String], tests: &Regex) -> (Vec<String>, Vec<String>) {
    failed.iter().cloned().partition(|n| tests.is_match(n))
}

/// The events between two snapshots of one PR. `prev` is `None` the first time a PR is seen:
/// then only standing conditions fire (failures, conflict, merge-ready, merged), never
/// transitions like draft to ready. Events use `next.updated_at` as their time so keys stay
/// stable across restarts.
pub fn diff_pr(
    prev: Option<&PrSnapshot>,
    next: &PrSnapshot,
    failed_checks: &[String],
    tests: &Regex,
) -> Vec<IntegrationEvent> {
    let target = EntityRef::Pr(next.pr.clone());
    let at = next.updated_at;
    let mut out = Vec::new();
    let mut push = |kind| out.push(IntegrationEvent::new(target.clone(), kind, at));

    let was_open = prev.is_none_or(|p| p.state == PrState::Open);
    match next.state {
        PrState::Merged if was_open => return vec![ev(&target, EventKind::PrMerged, at)],
        PrState::Closed if was_open => return vec![ev(&target, EventKind::PrClosed, at)],
        PrState::Merged | PrState::Closed => return Vec::new(),
        PrState::Open => {}
    }

    let same_sha = prev.is_some_and(|p| p.head_sha == next.head_sha);
    if let Some(p) = prev {
        if p.state != PrState::Open {
            push(EventKind::PrOpened { draft: next.draft });
        }
        match (p.draft, next.draft) {
            (true, false) => push(EventKind::PrReady),
            (false, true) => push(EventKind::PrDraft),
            _ => {}
        }
        if p.review != next.review {
            match next.review {
                ReviewDecision::Approved => push(EventKind::PrApproved),
                ReviewDecision::ChangesRequested => push(EventKind::PrChangesRequested),
                ReviewDecision::None | ReviewDecision::ReviewRequired => {}
            }
        }
    }

    let sha = || next.head_sha.clone();
    let changed = |was: bool| !(same_sha && was);
    match next.checks {
        CheckRollup::Failure if changed(prev.is_some_and(|p| p.checks == CheckRollup::Failure)) => {
            let (tests_failed, ci_failed) = split_failures(failed_checks, tests);
            if !tests_failed.is_empty() {
                push(EventKind::TestsFailed {
                    head_sha: sha(),
                    checks: tests_failed,
                });
            }
            if !ci_failed.is_empty() || failed_checks.is_empty() {
                push(EventKind::CiFailed {
                    head_sha: sha(),
                    checks: ci_failed,
                });
            }
        }
        CheckRollup::Success
            if prev.is_some()
                && changed(prev.is_some_and(|p| p.checks == CheckRollup::Success)) =>
        {
            push(EventKind::CiPassed { head_sha: sha() });
        }
        _ => {}
    }
    match next.mergeable {
        Mergeable::Conflict
            if changed(prev.is_some_and(|p| p.mergeable == Mergeable::Conflict)) =>
        {
            push(EventKind::MergeConflict { head_sha: sha() })
        }
        Mergeable::Behind if changed(prev.is_some_and(|p| p.mergeable == Mergeable::Behind)) => {
            push(EventKind::BranchBehind { head_sha: sha() })
        }
        _ => {}
    }
    if is_merge_ready(next) && changed(prev.is_some_and(is_merge_ready)) {
        push(EventKind::PrMergeReady { head_sha: sha() });
    }
    out
}

fn ev(target: &EntityRef, kind: EventKind, at: pabrica_core::Timestamp) -> IntegrationEvent {
    IntegrationEvent::new(target.clone(), kind, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pabrica_core::PrRef;

    fn base() -> PrSnapshot {
        PrSnapshot {
            pr: PrRef {
                provider: "github:github.com".into(),
                repo: "o/r".into(),
                number: 7,
            },
            title: "Fix login".into(),
            state: PrState::Open,
            draft: false,
            mergeable: Mergeable::Mergeable,
            review: ReviewDecision::ReviewRequired,
            checks: CheckRollup::Pending,
            head_sha: "aaa".into(),
            head_branch: "fix".into(),
            base_branch: "main".into(),
            open_threads: 0,
            updated_at: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            url: "https://github.com/o/r/pull/7".into(),
        }
    }

    fn kinds(prev: &PrSnapshot, next: &PrSnapshot, failed: &[&str]) -> Vec<EventKind> {
        let failed: Vec<String> = failed.iter().map(|s| s.to_string()).collect();
        diff_pr(Some(prev), next, &failed, &default_test_pattern())
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }

    #[test]
    fn identical_snapshots_yield_nothing() {
        let s = base();
        assert!(kinds(&s, &s, &[]).is_empty());
        let mut failing = base();
        failing.checks = CheckRollup::Failure;
        failing.mergeable = Mergeable::Conflict;
        assert!(kinds(&failing, &failing, &["build"]).is_empty());
    }

    #[test]
    fn draft_to_ready() {
        let mut prev = base();
        prev.draft = true;
        assert_eq!(kinds(&prev, &base(), &[]), vec![EventKind::PrReady]);
        assert_eq!(kinds(&base(), &prev, &[]), vec![EventKind::PrDraft]);
    }

    #[test]
    fn approval() {
        let mut next = base();
        next.review = ReviewDecision::Approved;
        assert_eq!(kinds(&base(), &next, &[]), vec![EventKind::PrApproved]);
        next.review = ReviewDecision::ChangesRequested;
        assert_eq!(
            kinds(&base(), &next, &[]),
            vec![EventKind::PrChangesRequested]
        );
    }

    #[test]
    fn failed_checks_split_into_tests_and_ci() {
        let mut next = base();
        next.checks = CheckRollup::Failure;
        assert_eq!(
            kinds(&base(), &next, &["unit-tests", "lint"]),
            vec![
                EventKind::TestsFailed {
                    head_sha: "aaa".into(),
                    checks: vec!["unit-tests".into()]
                },
                EventKind::CiFailed {
                    head_sha: "aaa".into(),
                    checks: vec!["lint".into()]
                },
            ]
        );
    }

    #[test]
    fn new_commit_that_fails_again_fires_again() {
        let mut prev = base();
        prev.checks = CheckRollup::Failure;
        let mut next = prev.clone();
        next.head_sha = "bbb".into();
        assert_eq!(
            kinds(&prev, &next, &["build"]),
            vec![EventKind::CiFailed {
                head_sha: "bbb".into(),
                checks: vec!["build".into()]
            }]
        );
    }

    #[test]
    fn green_after_red_is_ci_passed() {
        let mut prev = base();
        prev.checks = CheckRollup::Failure;
        let mut next = base();
        next.checks = CheckRollup::Success;
        assert_eq!(
            kinds(&prev, &next, &[]),
            vec![EventKind::CiPassed {
                head_sha: "aaa".into()
            }]
        );
    }

    #[test]
    fn conflict_and_behind() {
        let mut next = base();
        next.mergeable = Mergeable::Conflict;
        assert_eq!(
            kinds(&base(), &next, &[]),
            vec![EventKind::MergeConflict {
                head_sha: "aaa".into()
            }]
        );
        next.mergeable = Mergeable::Behind;
        assert_eq!(
            kinds(&base(), &next, &[]),
            vec![EventKind::BranchBehind {
                head_sha: "aaa".into()
            }]
        );
    }

    #[test]
    fn merge_and_close() {
        let mut next = base();
        next.state = PrState::Merged;
        assert_eq!(kinds(&base(), &next, &[]), vec![EventKind::PrMerged]);
        assert!(kinds(&next, &next, &[]).is_empty());
        next.state = PrState::Closed;
        assert_eq!(kinds(&base(), &next, &[]), vec![EventKind::PrClosed]);
    }

    #[test]
    fn merge_ready_fires_once_per_sha() {
        let mut prev = base();
        prev.review = ReviewDecision::Approved;
        let mut next = prev.clone();
        next.checks = CheckRollup::Success;
        assert_eq!(
            kinds(&prev, &next, &[]),
            vec![
                EventKind::CiPassed {
                    head_sha: "aaa".into()
                },
                EventKind::PrMergeReady {
                    head_sha: "aaa".into()
                },
            ]
        );
        assert!(kinds(&next, &next, &[]).is_empty());
        let mut draft = next.clone();
        draft.draft = true;
        assert!(!is_merge_ready(&draft));
    }

    #[test]
    fn first_sight_reports_standing_conditions_only() {
        let mut s = base();
        s.draft = true;
        s.checks = CheckRollup::Failure;
        let evs = diff_pr(None, &s, &["build".into()], &default_test_pattern());
        let kinds: Vec<_> = evs.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![EventKind::CiFailed {
                head_sha: "aaa".into(),
                checks: vec!["build".into()]
            }]
        );
        assert_eq!(evs[0].key, "github:github.com/o/r#7:ci_failed@aaa");
        assert!(diff_pr(None, &base(), &[], &default_test_pattern()).is_empty());
    }
}
