# Code review 2: commits 0210757..637d59c

Read-only review of everything committed since `0210757`: the review fixes, U3 usage, paging, issue mentions, auto-push, allowed tools, agent pools, send back and snooze. Every finding is **confirmed** (traced through the code) unless marked **plausible**. Line numbers are at `637d59c`; another agent was editing while I read, so they may drift by a few lines.

## Summary

- **Fix first:** an untrusted review session can still create work for a trusted agent (finding 1). No API call is tied to the session that sends it (finding 2).
- **Counts:** 1 critical, 1 high, 7 medium (1 plausible), 3 low.
- **Not covered:** board virtualisation and the diagram lightbox (UI only), and the GraphQL paging cursors in depth.

## Findings

| # | Severity | file:line | Problem | Failure scenario | Suggested fix |
|---|---|---|---|---|---|
| 1 | critical | `pabrica-orchestrator/src/events.rs:711-716` | `untrusted_may_run` approves any plain `pabrica api` call not in `ALWAYS_ASK`. That includes `row.create`, `task.create`, `task.reply`, `row.update` and `chat.send`. | A stranger's PR tells the reviewer to run `pabrica api row.create '{"kind":"feature","repo":"app","title":"x","body_md":"..."}'`. A trusted Developer starts in your repo with `acceptEdits`, your `allowed_tools`, and auto-push. | Allow only read methods plus `TASK_AGENT_METHODS` (finding 2 limits those to the session's own task). |
| 2 | high | `engine.rs:958-975`, `pabrica-core/src/protocol.rs:751` | Fix 3 blocks a few methods, but no call is tied to its session. Any agent may `task.complete`, `task.block`, `task.reopen` or `task.snooze` any task. `task.snooze` and `task.reopen` also work on Merge and Human review tasks. `config.patch` and `terminal.*` are open to the socket. | A prompt-injected agent completes another row's Develop task, which pushes that branch (see 3). Or it snoozes your Merge task until 2099, and it never comes back. | Have the CLI send `PABRICA_SESSION_ID`. Let a session touch only its own task. Add snooze and reopen to the Human review and Merge guard. Make `config.patch` and `terminal.*` window-only. |
| 3 | medium | `state.rs:1084-1115` | `TaskComplete` queues `PushBranch` and the artifacts before `move_task`. When the transition fails, the error comes back, but the push and artifacts still go out. | `task.complete` on a Waiting Develop task returns "illegal transition" and still pushes the half-done branch. | Call `move_task` first, then queue the push and artifacts. |
| 4 | medium | `workspace.rs:221-225`, `events.rs:296` | Nothing ever sets `row.branch` from a PR's `head_branch`. A non-review row with a PR but no branch (a pasted PR URL, or `row.update` with a `pr`) gets a new `pabrica/<slug>` branch off the default branch. | You paste your PR's URL to make a row. Fix CI runs on a fresh branch from `main`, not on the PR's code. Auto-push makes a new branch, and the PR never gets the fix. | Set `row.branch` from `head_branch` when a PR is linked or created from a URL. For your own PRs, check out the head. |
| 5 | medium | `workspace.rs:242`, `:336-360` | With `clone` isolation, the clone's `origin` is the local repo folder, so auto-push goes there. | Push fails, because that branch is checked out in the source repo. Or it lands only on your disk while the card says "Pushed", and no PR ever appears. | After cloning, set `origin` to the source repo's `origin` URL. |
| 6 | medium | `workspace.rs:199-202` | With `in_place`, a PR review row checks out the stranger's PR head (detached) in your own repo folder. | After you release the hold, your working repo, and the editor and shell sessions open in it, sit on untrusted code with its `.vscode` and `.claude` files. | Refuse untrusted rows on `in_place` repos, or give them a temporary worktree. |
| 7 | medium | `pabrica-integrations/src/github/mod.rs:370-386` | `issue_updates` is recorded before the comments are fetched. A failed fetch then hides the issue until it changes again. A 404 on a tracked issue fails every round. | A network blip during the fetch loses your new `@claude` mention for good. A deleted tracked issue stops every GitHub round, and backoff slows all polling. | Record `updated_at` only after a successful fetch. Skip 404 and 403 for each issue. |
| 8 | medium | `pabrica-integrations/src/gitlab/mod.rs:398`, `:421` | `poll_issues` returns any error other than 404 for a single issue. That fails the whole round, every round. | You lose access to one issue (403). Every GitLab round then fails, and discovery reruns every round. This is finding 12 again. | Log the error and skip that issue. |
| 9 | medium (plausible) | `pabrica-agents/src/stream.rs:337-351` | When the CLI sends no per-turn usage, the turn is the growth of the cumulative `modelUsage`. `seen_usage` starts empty in each process. | If `--resume` restores the session's cumulative usage, the first turn after a resume records the whole session again, so the cost is counted twice. | Store the last cumulative usage for each `claude_session_id`, and use it as the baseline on resume. |
| 10 | low | `pabrica-ui/src/board/mod.rs:206`, `pabrica-config/src/store.rs:208` | Every typing pause in the board filter runs `config.patch`. `render` rewrites the whole of `config.yaml` without comments. | The first filter wipes the commented docs from the default config. A hand edit that has not reloaded yet can be overwritten. | Keep UI state in the store's key-value table, not in `config.yaml`. |
| 11 | low | `workspace.rs:343-350` | The guard against pushing the default branch falls back to `main` when `default_branch` is unset and `origin/HEAD` is missing. | The repo's default is `master`, and the row's branch was set to `master` (with `row.update`, see 1). `master` is pushed straight to origin. | Ask `git ls-remote --symref origin HEAD`, or push only branches the row created. |
| 12 | low | `pabrica-config/src/config.rs:122`, `state.rs` `roster` | `count` has no upper bound. Agent ids come from names, so `count: 2` on "Developer" clashes with an entry named "Developer 2". | Two agents share the id `developer-2`, so the busy set and the assignments mix them up. A typo like `count: 100000` builds 100,000 agents. | Cap `count`, and reject duplicate ids in `validate`. |

## Details

**1 and 2 together.** Fix 2 keeps the untrusted process away from files and the shell. Its `pabrica api` channel is still a way out, though. It can write rows and tasks that trusted agents act on. It can also complete, snooze or reopen other rows' tasks. Hold-on-review (`hold = true`) only delays this until you release the hold.

**3.** Other arms of the same match may also queue effects before they validate. Check that pattern across `State::command`.

## Checked and fine

- **Heredoc form:** `heredoc_api_call` needs a quoted delimiter. The closing line must be the last line, and no line in the body may match it. The call part goes through `api_call`. I found no way to smuggle in a second command.
- **Chat auto-approve:** it approves only read methods. Writes also need "allow changes" and must be outside `ALWAYS_ASK`.
- **Merge:** the SHA is sent and checked again at confirm time.
- **Single instance:** the pipe has a protected only-me DACL, the server's owner SID is checked, and the data folder lock works.
- **`PABRICA_E2E_SOCKET_AS_UI`:** it sits behind `cfg!(debug_assertions)`, and the release profile does not turn that on.
- **`allowed_tools`:** untrusted sessions skip it, and it only comes from your own config.
- **Slots:** finishing processes and live sessions waiting on you hold a slot. `FINISH_GRACE` limits finishing to 120 s.
- **Snooze:** it survives a restart through the key-value table.
- **Usage:** records go to the task first, then the chat, so they are not counted for both.
