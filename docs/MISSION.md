# Mission: build "pabrica"

Read `docs/ORIGINAL-PROMPT.md` first. That is the full product ask (voice-dictated, so interpret it).
Work independently: use the `independent` skill. Do not ask the user anything. Decide with sensible defaults, record each decision in `docs/DECISIONS.md`, and report all of it in one batch at the end.

## Where and how

- App name: **pabrica**. Folder: `C:\Dev\pabrica` (this folder). Rust, GPUI, single executable.
- GitHub repo: public, under the user's personal account **ccldd** (see memory note `tallyapp-project`: `gh auth switch --user ccldd`, and `git config --local credential.https://github.com.username ccldd` so pushes use ccldd; never change the global git config). Repo name `pabrica`.
- Push straight to `main` (the user said so for this repo). Push after each meaningful step.
- CI: GitHub Actions that builds and tests on every push (Windows + Linux at least; macOS if cheap). Keep it green.
- Config: YAML at `$XDG_CONFIG_HOME/pabrica/config.yaml` (default `~/.config/pabrica/config.yaml`, also on Windows). Secrets in the OS keystore (use the `keyring` crate).
- No git worktrees for your own work. Use `git switch -c` if you need a branch.
- Check library docs with the context7 MCP before using GPUI, keyring, the Claude Agent SDK and so on. GPUI changes fast: pin versions.

## How to work

1. Plan first: write `docs/PLAN.md` (architecture, crate layout, milestones, which parts can run in parallel).
2. Keep specs as you go: one markdown file per feature in `docs/specs/` saying what it does and what is done. Update it with every change.
3. Spin up work in parallel with subagents (Agent tool, `run_in_background`), one per independent module (e.g. data model + sqlite store, orchestrator, GitHub/ADO integrations, GPUI shell and sidebar, board view, settings, todo, search, Claude SDK/terminal, theming + LLM-editable config). Give each a full brief. Avoid two agents editing the same file. Integrate and keep `main` building.
4. Get an end-to-end vertical slice building early (window opens, sidebar, board with fake data), then fill in.
5. LLM-customisable like herdr: a CLI/socket API (e.g. `pabrica api ...`, JSON) that a Claude session can drive from the shell instead of an MCP server, plus a themes folder and docs for it.
6. Usage limit: if you hit a Claude usage limit, wait for it to reset and carry on. STOP all work if weekly usage reaches 70%.

## Keep a log (most important)

The user will switch this session off and resume it later. Keep `docs/LOG.md` as an append-only, timestamped log: what you did, what is in flight (which subagents, on what), what is next, what is blocked, every decision. Update it after every step, not at the end. Commit and push it with the code. On start, if `docs/LOG.md` exists, read it and resume from the last entry instead of starting over.

## Models (added by the user)

- **Fable** is allowed for planning and design only: PLAN.md, specs, architecture, orchestrator design, reviewing plans.
- **Opus** strictly for everything else: implementation, tests, CI, docs, refactors. Set `model: "opus"` on every implementation or test subagent. Never use Sonnet or Haiku.
- Record which model did what in docs/LOG.md.

## GitHub account (added by Butler)

NEVER run `gh auth switch`. It changes the active account for every session on this PC and broke work sessions. Use the ccldd account per command only: `GH_TOKEN=$(gh auth token --user ccldd) gh ...` (PowerShell: `$env:GH_TOKEN = gh auth token --user ccldd`, scoped to that command or script), and push with `git -c credential.helper= -c credential.helper='!gh auth git-credential' ...` using that token, or the repo-local credential.username override. Leave the active account as lindsenC-gallagher.
