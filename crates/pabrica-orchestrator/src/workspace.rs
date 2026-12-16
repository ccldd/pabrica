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
    async fn remove(&self, row: &Row, repo: Option<&RepoConfig>) -> Result<(), WorkspaceError>;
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
        if repo.isolation == Isolation::InPlace {
            return Ok(Workspace {
                path: repo.path.clone(),
                branch: row.branch.clone(),
            });
        }
        let review = row.kind == pabrica_core::RowKind::PrReview;
        let branch = (!review).then(|| {
            row.branch
                .clone()
                .unwrap_or_else(|| format!("pabrica/{}", row_slug(row)))
        });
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

    async fn remove(&self, row: &Row, repo: Option<&RepoConfig>) -> Result<(), WorkspaceError> {
        let path = self.place(row, repo);
        if !path.exists() {
            return Ok(());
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
        ws.remove(&a, Some(&repo)).await.unwrap();
        assert!(!wa.path.exists());
    }
}
