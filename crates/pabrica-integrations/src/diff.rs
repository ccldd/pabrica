//! Snapshot diffing shared by the GitHub and GitLab providers. Owned by stream S3.

use pabrica_core::{
    CheckRollup, EntityRef, EventKind, Identity, IntegrationEvent, Mergeable, PrSnapshot, PrState,
    ReviewDecision, Timestamp,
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

/// The first 200 characters of a comment, on one line.
pub fn excerpt(body: &str) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(200) {
        Some((i, _)) => format!("{}...", &flat[..i]),
        None => flat,
    }
}

/// One comment on a PR or MR, in any thread, as the `@claude` scan needs it.
#[derive(Clone, Debug)]
pub struct Remark {
    pub id: String,
    /// A GitHub app shows as `name[bot]`, so it never matches a person called `name`.
    pub author: String,
    pub body: String,
    pub url: String,
    pub at: Timestamp,
}

/// True when the text says `@claude` as a whole word, in any case. Code and quotes count too.
pub fn mentions_claude(body: &str) -> bool {
    static RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^\w@./-])@claude(?:$|[^\w-])").expect("constant regex")
    });
    RE.is_match(body)
}

/// The Claude app first posts a "working" comment, then edits it into the answer.
fn is_progress(body: &str) -> bool {
    let b = body.to_lowercase();
    b.contains("claude code is working") || b.contains("claude is working")
}

/// `ClaudeMention` for each of my comments that says `@claude`, and `ClaudeAnswered` once the
/// bot replies to it. My mentions take bot replies in order: each gets the first reply after
/// it that no earlier one took. Others' mentions are ignored. On first sight of a PR,
/// mentions already answered are history and make nothing.
pub fn claude_events(
    target: &EntityRef,
    remarks: &[Remark],
    me: &Identity,
    bot: &str,
    first_sight: bool,
) -> Vec<IntegrationEvent> {
    let mut sorted: Vec<&Remark> = remarks.iter().collect();
    sorted.sort_by_key(|r| r.at);
    let is_bot = |r: &Remark| r.author.eq_ignore_ascii_case(bot);
    let mut taken = vec![false; sorted.len()];
    let mut out = Vec::new();
    for (i, m) in sorted.iter().enumerate() {
        if is_bot(m) || !me.is(&m.author) || !mentions_claude(&m.body) {
            continue;
        }
        let answer = (i + 1..sorted.len())
            .find(|&j| !taken[j] && is_bot(sorted[j]) && !is_progress(&sorted[j].body));
        if let Some(j) = answer {
            taken[j] = true;
        }
        if first_sight && answer.is_some() {
            continue;
        }
        let kind = EventKind::ClaudeMention {
            comment_id: m.id.clone(),
            author: m.author.clone(),
            excerpt: excerpt(&m.body),
            url: m.url.clone(),
        };
        out.push(ev(target, kind, m.at));
        if let Some(a) = answer.map(|j| sorted[j]) {
            let kind = EventKind::ClaudeAnswered {
                comment_id: m.id.clone(),
                author: a.author.clone(),
                excerpt: excerpt(&a.body),
                url: a.url.clone(),
            };
            out.push(ev(target, kind, a.at));
        }
    }
    out
}

/// [`claude_events`] for one poll, plus the keys that are history. On a PR's first sight the
/// mentions already answered are history: kept in `snaps`, so no later poll or restart raises
/// them either.
pub fn claude_events_once(
    snaps: &dyn crate::SnapshotStore,
    target: &EntityRef,
    remarks: &[Remark],
    me: &Identity,
    bot: &str,
    first_sight: bool,
) -> (Vec<IntegrationEvent>, Vec<String>) {
    let all = claude_events(target, remarks, me, bot, false);
    if first_sight {
        let kept = claude_events(target, remarks, me, bot, true);
        let history: Vec<String> = all
            .iter()
            .filter(|e| !kept.iter().any(|k| k.key == e.key))
            .map(|e| e.key.clone())
            .collect();
        if let EntityRef::Pr(pr) = target
            && !history.is_empty()
        {
            snaps.add_history(pr, &history);
        }
        return (kept, history);
    }
    let history = match target {
        EntityRef::Pr(pr) => snaps.history(pr),
        _ => Vec::new(),
    };
    let events = all
        .into_iter()
        .filter(|e| !history.contains(&e.key))
        .collect();
    (events, Vec::new())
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

#[cfg(test)]
mod claude_tests {
    use super::*;
    use pabrica_core::PrRef;

    fn target() -> EntityRef {
        EntityRef::Pr(PrRef {
            provider: "github:github.com".into(),
            repo: "o/r".into(),
            number: 7,
        })
    }

    fn me() -> Identity {
        Identity {
            provider: "github:github.com".into(),
            login: "octo-me".into(),
            display_name: None,
        }
    }

    fn remark(id: &str, author: &str, body: &str, minute: i64) -> Remark {
        Remark {
            id: id.into(),
            author: author.into(),
            body: body.into(),
            url: format!("https://example.test/c/{id}"),
            at: chrono::DateTime::from_timestamp(1_800_000_000 + minute * 60, 0).unwrap(),
        }
    }

    fn kinds(remarks: &[Remark], first_sight: bool) -> Vec<EventKind> {
        claude_events(&target(), remarks, &me(), "claude[bot]", first_sight)
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }

    #[test]
    fn claude_is_a_whole_word_in_any_case() {
        for yes in [
            "@claude please look",
            "Hey @Claude, why?",
            "ping @CLAUDE.",
            "(@claude)",
            "`@claude` in code still counts",
            "> @claude quoted counts too",
            "line one\n@claude on line two",
        ] {
            assert!(mentions_claude(yes), "{yes}");
        }
        for no in [
            "claude without the at",
            "@claudette",
            "@claude-bot",
            "@claude_code",
            "mail me at x@claude.ai",
            "@someone/claude",
        ] {
            assert!(!mentions_claude(no), "{no}");
        }
    }

    #[test]
    fn only_my_mentions_count_and_a_later_bot_reply_answers_them() {
        let remarks = [
            remark("1", "sam", "@claude what about me?", 0),
            remark("2", "octo-me", "@claude why is the list slow?", 1),
            remark("3", "claude[bot]", "Claude Code is working…", 2),
            remark("4", "claude[bot]", "It re-sorts on every poll.", 3),
        ];
        let got = kinds(&remarks, false);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(
            matches!(&got[0], EventKind::ClaudeMention { comment_id, .. } if comment_id == "2")
        );
        assert!(matches!(
            &got[1],
            EventKind::ClaudeAnswered { comment_id, excerpt, url, .. }
                if comment_id == "2" && excerpt == "It re-sorts on every poll."
                    && url.ends_with("/c/4")
        ));
    }

    #[test]
    fn a_working_comment_or_an_earlier_reply_is_not_an_answer() {
        let remarks = [
            remark("0", "claude[bot]", "Earlier answer to something else", 0),
            remark("1", "octo-me", "@claude fix the flaky test", 1),
            remark("2", "claude[bot]", "Claude Code is working… ⏳", 2),
            remark("3", "claude", "A person named claude is not the bot", 3),
        ];
        let got = kinds(&remarks, false);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(matches!(&got[0], EventKind::ClaudeMention { .. }));
    }

    #[test]
    fn first_sight_skips_mentions_already_answered() {
        let remarks = [
            remark("1", "octo-me", "@claude old question", 0),
            remark("2", "claude[bot]", "Old answer", 1),
            remark("3", "octo-me", "@claude new question", 2),
        ];
        let got = kinds(&remarks, true);
        assert_eq!(got.len(), 1);
        assert!(
            matches!(&got[0], EventKind::ClaudeMention { comment_id, .. } if comment_id == "3")
        );
        // Keys follow the comment id, so a repeat poll dedupes.
        let evs = claude_events(&target(), &remarks, &me(), "claude[bot]", true);
        assert_eq!(evs[0].key, "github:github.com/o/r#7:claude_mention:3");
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;
    use pabrica_core::PrRef;

    fn r(id: &str, author: &str, body: &str, min: i64) -> Remark {
        Remark {
            id: id.into(),
            author: author.into(),
            body: body.into(),
            url: format!("https://github.com/o/r/pull/7#c{id}"),
            at: chrono::DateTime::from_timestamp(1_800_000_000 + min * 60, 0).unwrap(),
        }
    }

    #[test]
    fn one_bot_reply_answers_only_the_first_of_two_mentions() {
        let target = EntityRef::Pr(PrRef {
            provider: "github:github.com".into(),
            repo: "o/r".into(),
            number: 7,
        });
        let me = Identity {
            provider: "github:github.com".into(),
            login: "octo-me".into(),
            display_name: None,
        };
        let remarks = [
            r("1", "octo-me", "@claude first?", 0),
            r("2", "octo-me", "@claude second?", 1),
            r("3", "claude[bot]", "Answer to the first.", 2),
        ];
        let answered: Vec<String> = claude_events(&target, &remarks, &me, "claude[bot]", false)
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::ClaudeAnswered { comment_id, .. } => Some(comment_id),
                _ => None,
            })
            .collect();
        assert_eq!(answered, ["1"], "the second mention is still open");
    }

    #[test]
    fn a_mention_answered_before_tracking_stays_history_after_a_restart() {
        let pr = PrRef {
            provider: "github:github.com".into(),
            repo: "o/r".into(),
            number: 7,
        };
        let target = EntityRef::Pr(pr);
        let me = Identity {
            provider: "github:github.com".into(),
            login: "octo-me".into(),
            display_name: None,
        };
        let mut remarks = vec![
            r("1", "octo-me", "@claude old?", 0),
            r("2", "claude[bot]", "Old answer.", 1),
        ];
        let snaps = crate::MemorySnapshots::default();
        let (first, history) =
            claude_events_once(&snaps, &target, &remarks, &me, "claude[bot]", true);
        assert!(first.is_empty());
        assert_eq!(history.len(), 2);
        // A new process: nothing in memory, the snapshot store remembers.
        remarks.push(r("3", "octo-me", "@claude new?", 2));
        let (later, _) = claude_events_once(&snaps, &target, &remarks, &me, "claude[bot]", false);
        let ids: Vec<&str> = later
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::ClaudeMention { comment_id, .. } => Some(comment_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["3"]);
        assert_eq!(later.len(), 1);
    }
}
