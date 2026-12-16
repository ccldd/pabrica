//! The provider trait every host implements. Owned by stream S3.

use async_trait::async_trait;
use pabrica_core::{
    Identity, IntegrationEvent, MergeMethod, PrDetail, PrRef, ProviderId, RateState, RemoteHit,
    WorkItemDetail, WorkItemRef,
};

/// What the poller should watch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracked {
    /// PRs on rows in flight poll faster.
    pub hot_prs: Vec<PrRef>,
    pub cold_prs: Vec<PrRef>,
    pub work_items: Vec<WorkItemRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProviderAction {
    MarkReady(PrRef),
    Merge { pr: PrRef, method: MergeMethod },
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("sign-in failed")]
    Auth,
    #[error("rate limited")]
    RateLimited,
    #[error("not supported by this provider")]
    Unsupported,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("http error: {0}")]
    Http(String),
    #[error("{0}")]
    Other(String),
}

#[async_trait]
pub trait Provider: Send + Sync {
    /// e.g. `github:github.com`.
    fn id(&self) -> ProviderId;
    async fn identity(&self) -> Result<Identity, ProviderError>;
    async fn poll(&self, tracked: &Tracked) -> Result<Vec<IntegrationEvent>, ProviderError>;
    async fn pr_detail(&self, pr: &PrRef, fresh: bool) -> Result<PrDetail, ProviderError>;
    async fn work_item_detail(
        &self,
        wi: &WorkItemRef,
        fresh: bool,
    ) -> Result<WorkItemDetail, ProviderError>;
    async fn search(&self, query: &str) -> Result<Vec<RemoteHit>, ProviderError>;
    async fn act(&self, action: ProviderAction) -> Result<(), ProviderError>;
    fn rate(&self) -> RateState;
}
