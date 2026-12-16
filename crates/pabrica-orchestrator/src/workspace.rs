//! One git worktree and branch per row. Owned by stream S8.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use pabrica_config::{Isolation, RepoConfig};
use pabrica_core::Row;
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("git failed: {0}")]
    Git(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Not removed, so no work is lost.
    #[error("kept {path}: {why}")]
    Kept { path: String, why: String },
}

/// A prepared working folder, and the branch it is on when the row owns one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub path: PathBuf,
    pub branch: Option<String>,
}

#[async_trait]
pub trait Workspaces: Send + Sync {
    /// The row's folder. With no repo, a scratch folder.
    async fn ensure(
        &self,
        row: &Row,
        repo: Option<&RepoConfig>,
    ) -> Result<Workspace, WorkspaceError>;
    /// Deletes the folder, unless it holds uncommitted work, or commits that are not pushed
    /// and not `merged`.
    async fn remove(
        &self,
        row: &Row,
        repo: Option<&RepoConfig>,
        merged: bool,
    ) -> Result<(), WorkspaceError>;
}

/// `fix-login-a1b2c3`: the title, then the end of the row id so slugs never collide.
pub fn row_slug(row: &Row) -> String {
    let mut s: String = row
        .title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s: String = s.trim_matches('-').chars().take(40).collect();
    let id = row.id.as_str();
    let tail = &id[id.len().saturating_sub(6)..];
    format!("{}-{tail}", s.trim_end_matches('-'))
}

/// Worktrees under `<data>/worktrees/<repo>/<row-slug>`, using the `git` CLI.
pub struct GitWorkspaces {
    pub root: PathBuf,
}

impl GitWorkspaces {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: data_dir.to_path_buf(),
        }
    }

    fn place(&self, row: &Row, repo: Option<&RepoConfig>) -> PathBuf {
        match repo {
            Some(r) => self
                .root
                .join("worktrees")
                .join(r.id.as_str())
                .join(row_slug(row)),
            None => self.root.join("scratch").join(row_slug(row)),
        }
    }
}

async fn git(cwd: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(WorkspaceError::Git(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// The ref a PR's head can be fetched from, by host.
fn pr_head_ref(row: &Row) -> Option<String> {
    let pr = row.pr.as_ref()?;
    if pr.provider.as_str().starts_with("gitlab") {
        Some(format!("merge-requests/{}/head", pr.number))
    } else {
        Some(format!("pull/{}/head", pr.number))
    }
}

/// Why deleting `path` would lose work: uncommitted changes, or (when `pushed` names the base
/// branch) commits on no remote and not on the base.
async fn unsaved_work(path: &Path, pushed: Option<&str>) -> Result<Option<String>, WorkspaceError> {
    if !git(path, &["status", "--porcelain"]).await?.is_empty() {
        return Ok(Some("it has uncommitted changes".into()));
    }
    if let Some(base) = pushed {
        let ahead = git(
            path,
            &["rev-list", "--count", "HEAD", "--not", "--remotes", base],
        )
        .await?;
        if ahead != "0" {
            let s = if ahead == "1" {
                "commit that is"
            } else {
                "commits that are"
            };
            return Ok(Some(format!("it has {ahead} {s} not pushed")));
        }
    }
    Ok(None)
}

/// `in_place`: the repo folder itself, switched to the row's branch (or PR head) when clean.
async fn check_out_in_place(
    row: &Row,
    repo: &RepoConfig,
    branch: Option<String>,
) -> Result<Workspace, WorkspaceError> {
    let path = repo.path.clone();
    let current = git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    if branch.as_ref().is_some_and(|b| *b == current) {
        return Ok(Workspace { path, branch });
    }
    // Switching would carry someone else's half-done work onto this row's branch.
    if !git(&path, &["status", "--porcelain"]).await?.is_empty() {
        return Err(WorkspaceError::Git(format!(
            "{} has uncommitted changes on {current}; commit or stash them before this row runs",
            path.display()
        )));
    }
    match (&branch, pr_head_ref(row)) {
        (Some(b), _) => {
            let exists = git(
                &path,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{b}"),
                ],
            )
            .await
            .is_ok();
            if exists {
                git(&path, &["checkout", b]).await?;
            } else {
                let base = match &repo.default_branch {
                    Some(base) => base.clone(),
                    None => current,
                };
                git(&path, &["checkout", "-b", b, &base]).await?;
            }
        }
        (None, Some(head)) => {
            git(&path, &["fetch", "origin", &head]).await?;
            git(&path, &["checkout", "--detach", "FETCH_HEAD"]).await?;
        }
        (None, None) => {}
    }
    Ok(Workspace { path, branch })
}

#[async_trait]
impl Workspaces for GitWorkspaces {
    async fn ensure(
        &self,
        row: &Row,
        repo: Option<&RepoConfig>,
    ) -> Result<Workspace, WorkspaceError> {
        let path = self.place(row, repo);
        let Some(repo) = repo else {
            tokio::fs::create_dir_all(&path).await?;
            return Ok(Workspace { path, branch: None });
        };
        let review = row.kind == pabrica_core::RowKind::PrReview;
        let branch = (!review).then(|| {
            row.branch
                .clone()
                .unwrap_or_else(|| format!("pabrica/{}", row_slug(row)))
        });
        if repo.isolation == Isolation::InPlace {
            return check_out_in_place(row, repo, branch).await;
        }
        if path.exists() {
            return Ok(Workspace { path, branch });
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let p = path.to_string_lossy().to_string();
        let base = match &repo.default_branch {
            Some(b) => b.clone(),
            None => git(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"]).await?,
        };
        if repo.isolation == Isolation::Clone {
            let src = repo.path.to_string_lossy().to_string();
            git(&self.root, &["clone", "--branch", &base, &src, &p]).await?;
            if let Some(b) = &branch {
                git(&path, &["checkout", "-B", b]).await?;
            }
            return Ok(Workspace { path, branch });
        }
        match (&branch, pr_head_ref(row)) {
            (None, Some(head)) => {
                git(&repo.path, &["fetch", "origin", &head]).await?;
                git(
                    &repo.path,
                    &["worktree", "add", "--detach", &p, "FETCH_HEAD"],
                )
                .await?;
            }
            (None, None) => {
                git(&repo.path, &["worktree", "add", "--detach", &p, &base]).await?;
            }
            (Some(b), _) => {
                let exists = git(
                    &repo.path,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{b}"),
                    ],
                )
                .await
                .is_ok();
                if exists {
                    git(&repo.path, &["worktree", "add", &p, b]).await?;
                } else {
                    git(&repo.path, &["worktree", "add", "-b", b, &p, &base]).await?;
                }
            }
        }
        Ok(Workspace { path, branch })
    }

    async fn remove(
        &self,
        row: &Row,
        repo: Option<&RepoConfig>,
        merged: bool,
    ) -> Result<(), WorkspaceError> {
        let path = self.place(row, repo);
        if !path.exists() {
            return Ok(());
        }
        if repo.is_some_and(|r| r.isolation != Isolation::InPlace) {
            let review = row.kind == pabrica_core::RowKind::PrReview;
            let base = match repo.and_then(|r| r.default_branch.clone()) {
                Some(b) => b,
                None => git(&path, &["rev-parse", "--abbrev-ref", "origin/HEAD"])
                    .await
                    .unwrap_or_else(|_| "main".into()),
            };
            let pushed = (!review && !merged).then_some(base.as_str());
            if let Some(why) = unsaved_work(&path, pushed).await? {
                let path = path.display().to_string();
                return Err(WorkspaceError::Kept { path, why });
            }
        }
        match repo {
            Some(r) if r.isolation == Isolation::Worktree => {
                let p = path.to_string_lossy().to_string();
                git(&r.path, &["worktree", "remove", "--force", &p]).await?;
            }
            Some(r) if r.isolation == Isolation::InPlace => {}
            _ => tokio::fs::remove_dir_all(&path).await?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pabrica_core::*;

    fn row(title: &str) -> Row {
        Row {
            id: RowId::new(),
            kind: RowKind::Feature,
            title: title.into(),
            body_md: String::new(),
            state: RowState::Open,
            rank: 1,
            hold: false,
            parent: None,
            depends_on: vec![],
            repo: Some("app".into()),
            branch: None,
            pr: None,
            work_item: None,
            created_at: chrono::Utc::now(),
            closed_at: None,
        }
    }

    #[test]
    fn slugs_are_safe_and_unique() {
        let r = row("Fix: login / logout!!");
        let s = row_slug(&r);
        assert!(s.starts_with("fix-login-logout-"), "{s}");
        assert_ne!(s, row_slug(&row("Fix: login / logout!!")));
    }

    fn have_git() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok()
    }

    /// Uses the local `git` binary on a temp repo; no network.
    #[tokio::test]
    async fn two_rows_get_two_worktrees_on_two_branches() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec![
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        ] {
            git(&repo_path, &args).await.unwrap();
        }
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::Worktree,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let (a, b) = (row("First"), row("Second"));
        let wa = ws.ensure(&a, Some(&repo)).await.unwrap();
        let wb = ws.ensure(&b, Some(&repo)).await.unwrap();
        assert_ne!(wa.path, wb.path);
        assert_ne!(wa.branch, wb.branch);
        assert!(wa.path.join(".git").exists());
        let head = git(&wb.path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(Some(head), wb.branch);
        // Ensuring again is a no-op.
        assert_eq!(ws.ensure(&a, Some(&repo)).await.unwrap(), wa);
        ws.remove(&a, Some(&repo), false).await.unwrap();
        assert!(!wa.path.exists());
    }

    #[tokio::test]
    async fn in_place_checks_out_the_row_branch_and_refuses_a_dirty_tree() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        git(&repo_path, &["init", "-q", "-b", "main"])
            .await
            .unwrap();
        git(
            &repo_path,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "i",
            ],
        )
        .await
        .unwrap();
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::InPlace,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let (a, b) = (row("First"), row("Second"));
        let wa = ws.ensure(&a, Some(&repo)).await.unwrap();
        assert_eq!(wa.path, repo_path);
        let head = git(&repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(Some(head), wa.branch);
        std::fs::write(repo_path.join("wip.txt"), "half done").unwrap();
        // Same row: stays put. Another row: refused, the work stays on the first branch.
        assert_eq!(ws.ensure(&a, Some(&repo)).await.unwrap(), wa);
        let err = ws.ensure(&b, Some(&repo)).await.unwrap_err();
        assert!(err.to_string().contains("uncommitted"), "{err}");
        let head = git(&repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(Some(head), wa.branch);
    }

    #[tokio::test]
    async fn a_worktree_with_unsaved_work_is_kept() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        git(&repo_path, &["init", "-q", "-b", "main"])
            .await
            .unwrap();
        let commit = ["-c", "user.email=a@b", "-c", "user.name=t", "commit", "-q"];
        let mut args = commit.to_vec();
        args.extend(["--allow-empty", "-m", "i"]);
        git(&repo_path, &args).await.unwrap();
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::Worktree,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let a = row("Keep me");
        let w = ws.ensure(&a, Some(&repo)).await.unwrap();
        std::fs::write(w.path.join("wip.txt"), "half done").unwrap();
        let kept = ws.remove(&a, Some(&repo), false).await.unwrap_err();
        assert!(kept.to_string().contains("uncommitted"), "{kept}");
        git(&w.path, &["add", "."]).await.unwrap();
        let mut args = commit.to_vec();
        args.extend(["-m", "wip"]);
        git(&w.path, &args).await.unwrap();
        let kept = ws.remove(&a, Some(&repo), false).await.unwrap_err();
        assert!(
            kept.to_string().contains("1 commit that is not pushed"),
            "{kept}"
        );
        assert!(w.path.exists());
        // A merged PR's squashed commits are safe on the host.
        ws.remove(&a, Some(&repo), true).await.unwrap();
        assert!(!w.path.exists());
    }
}
