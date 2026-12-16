# GitHub integration

## What it does

The GitHub provider watches the pull requests (PRs) pabrica tracks and your notifications. It turns changes into normalized `IntegrationEvent`s, serves PR detail from cache, and performs the two write actions the app needs: mark ready for review, and merge. It also defines the `Provider` trait and the shared HTTP cache client that ADO and GitLab reuse.

## Behaviour the user sees

- **PR chips on rows update by themselves**: draft, open, approved, changes requested, merged, with check status.
- **New review comments, failed checks, conflicts and @mentions become tasks** within about a minute.
- **PRs that ask for your review appear as PR review rows** (setting, on by default).
- **Opening a PR shows it at once** from cache, then refreshes quietly.
- **You do not hit rate limits.** The status bar shows remaining quota, and polling slows down when it runs low.
- **Several accounts and hosts work**, including GitHub Enterprise.

## Polling design

| Loop | Call | Interval | Cost control |
|---|---|---|---|
| **Tracked PRs** | One GraphQL query for up to 50 PRs by node id: state, draft, mergeable, review decision, check rollup, head SHA, thread count, `updatedAt` | 60 s for rows in flight, 5 min for the rest | About 1 point per batch |
| **Notifications** | REST `GET /notifications?participating=true` | The server's `X-Poll-Interval`, at least 60 s | `If-Modified-Since`; a 304 is free |
| **Discovery** | Search `is:open is:pr review-requested:@me` and `author:@me` | 5 min | 2 calls |
| **Detail** | REST threads, comments, check runs for one PR | When its `updatedAt` changed, or when you open it | `If-None-Match` with the stored ETag |

- **Diffing**: the poller keeps the last `PrSnapshot` per PR in the store and compares it with the new one. Each difference is one event.
- **Rate limits**: every response updates `RateState` from the `x-ratelimit-*` headers. Under 20% remaining, intervals double. Under 5%, only rows in flight are polled. A 403 or 429 with `retry-after` pauses the provider until then.
- **Refresh now**: `r` on a row forces one poll for that PR.

## Key types

```rust
// provider.rs (shared)
#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;                       // e.g. "github:github.com"
    async fn identity(&self) -> Result<Identity, ProviderError>;
    async fn poll(&self, tracked: &Tracked) -> Result<Vec<IntegrationEvent>, ProviderError>;
    async fn pr_detail(&self, pr: &PrRef, fresh: bool) -> Result<PrDetail, ProviderError>;
    async fn work_item_detail(&self, wi: &WorkItemRef, fresh: bool) -> Result<WorkItemDetail, ProviderError>;
    async fn search(&self, query: &str) -> Result<Vec<RemoteHit>, ProviderError>;
    async fn act(&self, action: ProviderAction) -> Result<(), ProviderError>;
    fn rate(&self) -> RateState;
}

pub enum ProviderAction {
    MarkReady(PrRef),
    Merge { pr: PrRef, method: MergeMethod },
}

// core
pub struct IntegrationEvent { pub key: String, pub at: Timestamp, pub target: EntityRef, pub kind: EventKind }

pub enum EventKind {
    PrOpened { draft: bool }, PrDraft, PrReady, PrApproved, PrChangesRequested,
    PrMergeReady, PrMerged, PrClosed,
    ReviewThread { thread_id: String, author: String, is_bot: bool, excerpt: String, url: String },
    CiFailed { head_sha: String, checks: Vec<String> },
    TestsFailed { head_sha: String, checks: Vec<String> },
    CiPassed { head_sha: String },
    MergeConflict, BranchBehind,
    Mention { author: String, excerpt: String, url: String },
    ReviewRequested,
    WorkItemChanged { fields: Vec<String> },
}

pub struct PrSnapshot {
    pub pr: PrRef, pub title: String, pub state: PrState, pub draft: bool,
    pub mergeable: Mergeable, pub review: ReviewDecision, pub checks: CheckRollup,
    pub head_sha: String, pub head_branch: String, pub base_branch: String,
    pub open_threads: u32, pub updated_at: Timestamp, pub url: String,
}
```

```rust
// http.rs (shared)
pub struct CachedClient { /* reqwest::Client, Arc<dyn HttpCache> */ }
impl CachedClient {
    /// Sends If-None-Match / If-Modified-Since from the cache. On 304 returns the cached body.
    pub async fn get_json<T: DeserializeOwned>(&self, req: CachedRequest) -> Result<Cached<T>, HttpError>;
}
pub struct Cached<T> { pub value: T, pub from_cache: bool, pub fetched_at: Timestamp }
```

`poller.rs` runs one loop per provider, calls `poll`, saves snapshots and sends events to the engine.

## Event rules

- **`PrMergeReady`** fires once when a PR is approved, its checks pass, it is mergeable and it is not a draft.
- **`TestsFailed` or `CiFailed`**: a failed check whose name matches `test_check_pattern` (default `(?i)test`) is a test failure. Failures on one head SHA are grouped into one event.
- **`ReviewThread`** fires per unresolved thread not started by you. The event key is the thread id.
- **`Mention`** comes from notifications with reason `mention` or `team_mention`.
- **Event keys are stable**, so a restart or a repeat poll never duplicates a task.

## Auth

A personal access token per account, stored in the keyring (see `config-and-secrets.md`). It needs repo read, notifications read, and PR write for mark-ready and merge.

## Acceptance criteria

1. Tests use recorded JSON fixtures and a mock HTTP server. None touch the network.
2. Diffing two snapshots yields exactly the expected events for: draft to ready, approval, failed check, conflict, merge.
3. A second identical poll yields no events.
4. A 304 response returns the cached body and `from_cache: true`.
5. Low quota doubles the interval; a `retry-after` pauses polling.
6. `MarkReady` and `Merge` call the right endpoints and are only reachable through an explicit `Command`.
7. `pr_detail` returns title, markdown body, checks and threads for the native pane.

## Status

Not started.
