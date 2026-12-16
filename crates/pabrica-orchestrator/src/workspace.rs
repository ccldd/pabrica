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
    /// Pushes the row's branch to `origin`: never forced, never the default branch.
    async fn push(
        &self,
        _row: &Row,
        _repo: Option<&RepoConfig>,
    ) -> Result<PushOutcome, WorkspaceError> {
        Ok(PushOutcome::Skipped("pushing is not supported here".into()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Pushed {
        branch: String,
        commit: String,
    },
    /// Nothing to push to, such as a repo with no `origin`.
    Skipped(String),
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

/// The repo's default branch: config, then `origin/HEAD`, then what origin says. Never a guess.
async fn default_branch(repo: &RepoConfig, path: &Path) -> Option<String> {
    if let Some(b) = &repo.default_branch {
        return Some(b.clone());
    }
    if let Ok(b) = git(path, &["rev-parse", "--abbrev-ref", "origin/HEAD"]).await {
        return Some(b.trim_start_matches("origin/").to_owned());
    }
    let out = git(path, &["ls-remote", "--symref", "origin", "HEAD"])
        .await
        .ok()?;
    out.lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/"))
        .and_then(|l| l.split_whitespace().next())
        .map(str::to_owned)
}

/// Someone else's PR never runs in my own checkout: an `in_place` repo gives a review row a worktree.
fn sandboxed(row: &Row, repo: Option<&RepoConfig>) -> Option<RepoConfig> {
    let mut r = repo?.clone();
    if row.kind == pabrica_core::RowKind::PrReview && r.isolation == Isolation::InPlace {
        r.isolation = Isolation::Worktree;
    }
    Some(r)
}

async fn git(cwd: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        // A credential prompt would hang the engine; fail instead.
        .env("GIT_TERMINAL_PROMPT", "0")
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
        let repo = sandboxed(row, repo);
        let repo = repo.as_ref();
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
            // Pushes go where the source repo pushes, never back into the local folder.
            match git(&repo.path, &["remote", "get-url", "origin"]).await {
                Ok(url) => git(&path, &["remote", "set-url", "origin", &url]).await?,
                Err(_) => git(&path, &["remote", "remove", "origin"]).await?,
            };
            if let Some(b) = &branch {
                let start = match git(&path, &["fetch", "origin", b]).await {
                    Ok(_) => "FETCH_HEAD",
                    Err(_) => "HEAD",
                };
                git(&path, &["checkout", "-B", b, start]).await?;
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
                    // A PR's branch lives on origin: start from its head, not the default branch.
                    let start = match git(&repo.path, &["fetch", "origin", b]).await {
                        Ok(_) => "FETCH_HEAD",
                        Err(_) => base.as_str(),
                    };
                    git(&repo.path, &["worktree", "add", "-b", b, &p, start]).await?;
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
        let repo = sandboxed(row, repo);
        let repo = repo.as_ref();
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

    async fn push(
        &self,
        row: &Row,
        repo: Option<&RepoConfig>,
    ) -> Result<PushOutcome, WorkspaceError> {
        let skip = |why: &str| Ok(PushOutcome::Skipped(why.into()));
        let Some(repo) = repo else {
            return skip("the row has no repo");
        };
        if row.kind == pabrica_core::RowKind::PrReview {
            return skip("a PR review has no branch of its own");
        }
        let path = match repo.isolation {
            Isolation::InPlace => repo.path.clone(),
            _ => self.place(row, Some(repo)),
        };
        if !path.exists() {
            return skip("the row has no folder yet");
        }
        if git(&path, &["remote", "get-url", "origin"]).await.is_err() {
            return skip("the repo has no origin");
        }
        let branch = row
            .branch
            .clone()
            .unwrap_or_else(|| format!("pabrica/{}", row_slug(row)));
        let Some(default) = default_branch(repo, &path).await else {
            return skip("the default branch is unknown");
        };
        if branch == default {
            return skip("it is the default branch");
        }
        let commit = git(&path, &["rev-parse", &format!("refs/heads/{branch}")]).await?;
        let ahead = git(
            &path,
            &["rev-list", "--count", &format!("{default}..{commit}")],
        )
        .await;
        if ahead.is_ok_and(|n| n == "0") {
            return skip("the branch has no new commits");
        }
        // No `--force` and no `+` refspec: a diverged remote branch fails instead.
        let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
        git(&path, &["push", "--porcelain", "-u", "origin", &spec]).await?;
        Ok(PushOutcome::Pushed { branch, commit })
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

    #[tokio::test]
    async fn push_sends_the_row_branch_to_origin_without_force() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo_path, origin) = (dir.path().join("repo"), dir.path().join("origin.git"));
        std::fs::create_dir_all(&repo_path).unwrap();
        let commit = ["-c", "user.email=a@b", "-c", "user.name=t", "commit", "-q"];
        let mut args = commit.to_vec();
        args.extend(["--allow-empty", "-m", "i"]);
        git(&repo_path, &["init", "-q", "-b", "main"])
            .await
            .unwrap();
        git(&repo_path, &args).await.unwrap();
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::Worktree,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let a = row("Push me");
        let w = ws.ensure(&a, Some(&repo)).await.unwrap();
        let mut args = commit.to_vec();
        args.extend(["--allow-empty", "-m", "work"]);
        git(&w.path, &args).await.unwrap();
        let skipped = ws.push(&a, Some(&repo)).await.unwrap();
        assert_eq!(
            skipped,
            PushOutcome::Skipped("the repo has no origin".into())
        );

        let o = origin.to_string_lossy().to_string();
        git(dir.path(), &["init", "-q", "--bare", &o])
            .await
            .unwrap();
        git(&repo_path, &["remote", "add", "origin", &o])
            .await
            .unwrap();
        let PushOutcome::Pushed {
            branch,
            commit: sha,
        } = ws.push(&a, Some(&repo)).await.unwrap()
        else {
            panic!("not pushed")
        };
        assert_eq!(Some(branch.clone()), w.branch);
        let remote = git(&origin, &["rev-parse", &format!("refs/heads/{branch}")])
            .await
            .unwrap();
        assert_eq!(remote, sha);
        // With the commit on origin, the folder is safe to delete.
        ws.remove(&a, Some(&repo), false).await.unwrap();

        // The default branch is never pushed, even when a row names it.
        let mut main_row = row("On main");
        main_row.branch = Some("main".into());
        let in_place = RepoConfig {
            isolation: Isolation::InPlace,
            ..repo.clone()
        };
        let p = ws.push(&main_row, Some(&in_place)).await.unwrap();
        assert_eq!(p, PushOutcome::Skipped("it is the default branch".into()));
    }

    #[tokio::test]
    async fn a_row_on_a_remote_branch_starts_from_its_head() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo_path, origin) = (dir.path().join("repo"), dir.path().join("origin.git"));
        std::fs::create_dir_all(&repo_path).unwrap();
        let o = origin.to_string_lossy().to_string();
        let commit = ["-c", "user.email=a@b", "-c", "user.name=t", "commit", "-q"];
        let with = |m: &'static str| {
            let mut a = commit.to_vec();
            a.extend(["--allow-empty", "-m", m]);
            a
        };
        git(dir.path(), &["init", "-q", "--bare", &o])
            .await
            .unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            with("init"),
            vec!["remote", "add", "origin", &o],
            vec!["checkout", "-q", "-b", "feat-x"],
            with("pr work"),
            vec!["push", "-q", "origin", "feat-x"],
            vec!["checkout", "-q", "main"],
            vec!["branch", "-q", "-D", "feat-x"],
        ] {
            git(&repo_path, &args).await.unwrap();
        }
        let head = git(&origin, &["rev-parse", "refs/heads/feat-x"])
            .await
            .unwrap();
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::Worktree,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let mut r = row("My PR");
        r.branch = Some("feat-x".into());
        let w = ws.ensure(&r, Some(&repo)).await.unwrap();
        assert_eq!(git(&w.path, &["rev-parse", "HEAD"]).await.unwrap(), head);
    }

    #[tokio::test]
    async fn a_clone_pushes_to_the_source_repos_origin() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo_path, origin) = (dir.path().join("repo"), dir.path().join("origin.git"));
        std::fs::create_dir_all(&repo_path).unwrap();
        let o = origin.to_string_lossy().to_string();
        git(dir.path(), &["init", "-q", "--bare", &o])
            .await
            .unwrap();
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
            isolation: Isolation::Clone,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let lone = ws.ensure(&row("No origin"), Some(&repo)).await.unwrap();
        assert!(
            git(&lone.path, &["remote", "get-url", "origin"])
                .await
                .is_err()
        );
        git(&repo_path, &["remote", "add", "origin", &o])
            .await
            .unwrap();
        let w = ws.ensure(&row("Cloned"), Some(&repo)).await.unwrap();
        let url = git(&w.path, &["remote", "get-url", "origin"])
            .await
            .unwrap();
        assert_eq!(url, o);
        assert_eq!(
            git(&w.path, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .ok(),
            w.branch
        );
    }

    #[tokio::test]
    async fn a_review_row_on_an_in_place_repo_gets_its_own_worktree() {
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
            isolation: Isolation::InPlace,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let mut r = row("Their PR");
        r.kind = RowKind::PrReview;
        let w = ws.ensure(&r, Some(&repo)).await.unwrap();
        assert_ne!(w.path, repo_path);
        assert!(w.path.join(".git").exists());
        ws.remove(&r, Some(&repo), false).await.unwrap();
        assert!(!w.path.exists());
    }

    #[tokio::test]
    async fn a_master_default_is_found_on_origin_and_never_pushed() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo_path, origin) = (dir.path().join("repo"), dir.path().join("origin.git"));
        std::fs::create_dir_all(&repo_path).unwrap();
        let o = origin.to_string_lossy().to_string();
        git(dir.path(), &["init", "-q", "--bare", "-b", "master", &o])
            .await
            .unwrap();
        for args in [
            vec!["init", "-q", "-b", "master"],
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
            vec!["remote", "add", "origin", &o],
            vec!["push", "-q", "origin", "master"],
        ] {
            git(&repo_path, &args).await.unwrap();
        }
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: None,
            isolation: Isolation::InPlace,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let mut r = row("On master");
        r.branch = Some("master".into());
        let p = ws.push(&r, Some(&repo)).await.unwrap();
        assert_eq!(p, PushOutcome::Skipped("it is the default branch".into()));
    }
    #[tokio::test]
    async fn push_refuses_a_diverged_remote_branch() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo_path, origin) = (dir.path().join("repo"), dir.path().join("origin.git"));
        std::fs::create_dir_all(&repo_path).unwrap();
        let commit = ["-c", "user.email=a@b", "-c", "user.name=t", "commit", "-q"];
        let with = |m: &'static str| {
            let mut a = commit.to_vec();
            a.extend(["--allow-empty", "-m", m]);
            a
        };
        git(&repo_path, &["init", "-q", "-b", "main"])
            .await
            .unwrap();
        git(&repo_path, &with("i")).await.unwrap();
        let o = origin.to_string_lossy().to_string();
        git(dir.path(), &["init", "-q", "--bare", &o])
            .await
            .unwrap();
        git(&repo_path, &["remote", "add", "origin", &o])
            .await
            .unwrap();
        let repo = RepoConfig {
            id: "app".into(),
            path: repo_path.clone(),
            default_branch: Some("main".into()),
            isolation: Isolation::Worktree,
            allowed_tools: Vec::new(),
        };
        let ws = GitWorkspaces::new(&dir.path().join("data"));
        let a = row("Diverge");
        let w = ws.ensure(&a, Some(&repo)).await.unwrap();
        let b = w.branch.clone().unwrap();
        // Someone else put a different commit on origin's copy of the branch.
        git(&repo_path, &["branch", "other", "main"]).await.unwrap();
        git(&repo_path, &["checkout", "-q", "other"]).await.unwrap();
        git(&repo_path, &with("theirs")).await.unwrap();
        let spec = format!("other:refs/heads/{b}");
        git(&repo_path, &["push", "-q", "origin", &spec])
            .await
            .unwrap();
        git(&w.path, &with("mine")).await.unwrap();
        let err = ws.push(&a, Some(&repo)).await.unwrap_err();
        assert!(err.to_string().contains("git push"), "{err}");
    }
}
