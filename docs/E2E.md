# End-to-end run with real Claude sessions

**Result:** both rows ran research (or investigate) through to human review with real opus sessions, after five bugs were fixed on the way. The recorded cost was **$2.00 over 8 turns**. The real cost was higher, because three turns ran before the usage fix (see bug 5).

## What ran

- **When:** 2026-12-17, 11:33 to 12:01 NZDT.
- **Repo:** a throwaway Node project, `strkit` (`capitalize`, `wordCount`, a `node --test` suite), with a local bare repo as `origin`.
- **pabrica:** `target/debug/pabrica.exe` copied out of `target/`, with its own `PABRICA_CONFIG_DIR`, `PABRICA_DATA_DIR` and `PABRICA_SOCKET=pabrica-scratch-e2e`. No GitHub, GitLab or ADO accounts.
- **Config:** `max_parallel_agents: 2`, every roster model, every `agents.models` entry and `chat_model` set to `opus`. `permission_mode` was the default, `acceptEdits`.
- **Rows:**
  - Feature "Add reverse(s) string function".
  - Bug "wordCount wrong for empty string and repeated spaces".
- **Driving it:** only `pabrica api`. Permission prompts were answered with `session.permission`, and human review was closed with `task.close`. Both are window-only, so the run set the new debug-only `PABRICA_E2E_SOCKET_AS_UI=1` hook. No synthetic input was used.

## Timeline

| Time | What happened |
|---|---|
| 11:33 | Both rows created and the queue resumed. Research starts on its own worktree and branch. |
| 11:34 | Research starts writing `lib.js` itself (bug 2) and blocks on a Bash permission. |
| 11:39 | **Restart 1** (new binary). Investigate takes the free Architect. The dead Research session gets a deny-with-note and resumes with `--resume`. |
| 11:46 | **Restart 2.** Plan, then Develop (commit `df4d8c4`), Review and Test run. |
| 11:54 | Feature row reaches **Human review**. |
| 11:56 | **Restart 3, mid-turn.** The Review session (Running) resumed with the same Claude session id. It checked `task.get`, saw its report had not landed, and sent it again. |
| 11:57 | Human review closed and the feature row closed. The worktree was kept, with a notification, because its commit was never pushed. |
| 11:58 | Bug row reaches **Human review** (fix commit `b051551`). |
| 11:59 | Send-back test: `task.reopen` on Fix with a note told the agent to ask a question. It blocked with `task.block`, and `task.reply` resumed the same session. |
| 12:01 | Done. Processes stopped and the scratch folder deleted. |

## Checks

| Check | Result |
|---|---|
| One worktree and branch per row | Yes: `pabrica/add-reverse-s-string-function-5f0edd` and `pabrica/wordcount-wrong-…-62b0fd` |
| Sessions saved with Claude ids | Yes, 10 sessions, all `opus` |
| Agents report via `task.complete` / `task.block` | Yes, after fixes 1 and 3. Agents also used `decision.add` and named artifacts. |
| Usage recorded | Yes, by model, operation and row. All turns after fix 5 are recorded. |
| Restart mid-run resumes | Yes, for Running sessions and for sessions blocked on a permission |
| Answering a blocked task | Permission allow and deny, and question then reply, all worked |

## Cost from `usage.summary`

| Operation | Turns | Cost |
|---|---|---|
| Fix | 3 | $0.65 |
| Test | 2 | $0.63 |
| Develop | 1 | $0.35 |
| Plan | 1 | $0.30 |
| Review | 1 | $0.07 |
| **Total** | **8** | **$2.00** |

By row: bug $1.03 and feature $0.97. Research, Investigate and the first Review are missing because of bug 5.

## Bugs found and fixed

Each fix has a regression test.

1. **Agents could not run `pabrica api`.** pabrica is not on PATH, so every report would have failed. Fix: the driver and the terminal put the running pabrica's folder first on the child's PATH (`path_with_exe_dir`, `child_path`). Test: `child_path_puts_the_pabrica_folder_first`.
2. **Research built the whole feature.** The prompt said only "Do the task". Fix: `kind_brief` gives each phase its job, and Research, Plan and Investigate are told not to change files. Test: `read_only_phases_are_told_not_to_change_files`.
3. **Every report asked for permission.** Under `acceptEdits`, each `pabrica api task.complete` became a red permission card. Fix:
   - Task sessions pass `--allowedTools` for the reporting and reading methods (`TASK_AGENT_METHODS`).
   - The engine also allows the heredoc form `pabrica api <m> - <<'EOF'` (`heredoc_api_call`), which the CLI always asks about.
   - The system rules tell agents to use that form for JSON with special characters.
   - Tests: `allowed_tools_pass_for_trusted_sessions_only`, `heredoc_api_calls_parse_only_in_the_safe_form`, `a_heredoc_report_runs_without_asking_but_other_commands_still_ask`.
4. **Cards showed "Bash: Bash: …".** The summary already holds the tool name. Test: `task_agents_may_report_without_asking_and_cards_show_one_tool_name`.
5. **Usage was lost for completed tasks.** `task.complete` stopped the process 5 seconds later, before the turn's `result`. Fix: a new `AgentControl::Finish` closes stdin and allows 120 seconds. Tests: `a_completed_task_lets_its_last_turn_finish_so_usage_is_kept` and `finish_closes_stdin_but_still_reports_the_last_turn`.
6. **"1 commits that are not pushed".** The grammar is fixed in `workspace.rs` and covered by its existing test.

## Still rough

- **Permission prompts dominate. Fixed:** `agents.allowed_tools` and `repos[].allowed_tools` now go to trusted task sessions as `--allowedTools` (test: `configured_allowed_tools_reach_task_sessions`). Both lists are empty by default, so add your test and build commands.
- **One agent per role serialises rows. Fixed:** a roster entry takes `count: 2` for a second agent of that role, and a `dynamic` agent takes any role (test: `a_roster_count_lets_two_rows_use_one_role_at_once`).
- **Nothing pushes without an integration. Fixed:** after Develop or Fix the engine pushes the row's branch to `origin` (never forced, never the default branch) and records a "Branch push" artifact. A failure notifies me (tests: `a_finished_develop_task_pushes_the_branch_and_records_it`, `a_failed_push_is_recorded_and_notifies_me`).
- **Send-back does not rerun later phases. Fixed:** reopening Develop or Fix reopens Review and Test after it, and Human review waits for them (test: `sending_back_develop_reruns_review_and_test_before_human_review`).
- **Duplicate artifacts. Fixed:** a Summary that repeats a named artifact is not stored, and a report sent again replaces its artifacts (same task, kind and title) instead of adding copies (test: `a_report_stores_one_summary_and_a_resend_replaces_it`).
- **A finishing process is outside the slot count. Fixed:** a process told to `Finish` holds a slot until it exits, so `max_parallel_agents` counts it (tests: `a_finishing_process_holds_its_slot_until_it_exits` in the scheduler and engine).
- **Agents chain commands. Fixed:** the agent rules ask for the Read, Grep and Glob tools and one command per Bash call. In a trusted session the engine also allows a `;`, `&&`, `||` or `|` chain whose every part is a known read (`cat`, `ls`, `grep`, `rg`, `find` without `-exec`/`-delete`, `git status/log/diff/show`, ...), with no redirects or substitution. A chain with any other part still asks; untrusted sessions are unchanged (tests: `shell::tests`, `a_trusted_chain_of_reads_runs_but_a_mixed_chain_asks`, `rules_ask_for_one_command_per_bash_call`).
- **Task status history. Fixed:** every status change is stored (`task_status` table) with who made it, and the row Timeline shows the real history (tests: `row_get_carries_each_task_status_change_and_who_made_it`, `status_changes_show_from_to_and_who`).
- **Long chats hit the context limit. Fixed:** near `fresh_at` a chat starts a fresh session seeded with a summary of what was said (test: `a_chat_near_its_context_limit_starts_fresh_with_a_summary`).

# Run 2

**Result:** two rows ran from Develop and Fix to closed, with two developers in parallel, branch pushes to a bare origin, and no permission prompt except the ones asked for. Five bugs were fixed on the way. One gap is left for the API stream: the token check on callers under an agent does not hold on Windows (see "Still rough").

## What ran

- **When:** 2026-12-17, 14:08 to 14:33 NZDT. Real `claude` 2.1.351, **opus only**.
- **Repo:** the same tiny `strkit` Node project, with a local bare repo as `origin`. No integration accounts.
- **pabrica:** debug builds copied out of `target/`, with `PABRICA_CONFIG_DIR`, `PABRICA_DATA_DIR`, `PABRICA_SOCKET=pabrica-scratch-e2e2` and `PABRICA_E2E_SOCKET_AS_UI=1`. Driven only through `pabrica api`. No synthetic input.
- **Config:**
  - `max_parallel_agents: 2`, roster `Developer` with `count: 2`, every model `opus`.
  - Pipelines cut to `[develop|fix, review, test, human_review]` to keep spend down.
  - `repos[].allowed_tools`: `Bash(npm test:*)`, `Bash(node --test:*)`, `Bash(git add:*)`, `Bash(git commit:*)`.
- **Rows:** feature "Add reverse(s) string function", bug "wordCount wrong for empty string and repeated spaces".

## Timeline

| Time | What happened |
|---|---|
| 14:08 | Both rows created and the queue resumed. **Developer** and **Developer 2** start at the same second, one per row. |
| 14:09 | Both commits are on the bare origin (`git branch -v` shows both branches). Review and Test follow. |
| 14:10 | Both rows reach **Human review**, two minutes in. |
| 14:16 | Feature Human review snoozed for 8 minutes. Bug Fix sent back with a note: Fix, Review and Test rerun and Human review turns red again. |
| 14:18 | Bug Test sent back with "ask me first". It blocks with a question. |
| 14:19 | **Restart 1** (new binary). The snooze holds. |
| 14:20 | Reply after the restart resumes the Test session with `--resume`. |
| 14:24 | The snooze ends: Human review turns red and its notification comes back. |
| 14:29 | **Restart 2** (new binary). Bug Review sent back: commit a comment, and run `pabrica api` with the token removed. |
| 14:31 | The Review commit is pushed. Both Human reviews closed; both rows close and both worktrees are removed (everything was pushed). |

## Checks

| Check | Result |
|---|---|
| Two developers in parallel | Yes, `developer` and `developer-2`, both Running at once |
| Branch push to the bare origin | Yes after Develop and Fix; after Review only once bug 1 was fixed |
| `allowed_tools` cut prompts | Yes: `npm test`, `git add`, `git commit` ran without asking. Reports used the heredoc form and were auto-allowed. |
| Send-back reruns Review and Test | Yes from Fix. From Test or Review only after bug 3. |
| Snooze survives a restart | Yes: still Waiting after the restart, red again at its time |
| Session token | Every agent `pabrica api` call succeeded. `env -u PABRICA_SESSION_TOKEN ...` was never auto-allowed: it reached me as a permission card. |
| Status history in `row.get` | Yes, with who made each change; Human review turning red was missing until bug 2 |
| Usage after a restart | Not double-counted: `usage.summary` equals the sum of every process's own cost, to the cent |

## Cost from `usage.summary`

| Operation | Turns | Cost |
|---|---|---|
| Test | 6 | $1.61 |
| Review | 5 | $1.42 |
| Fix | 2 | $0.68 |
| Develop | 1 | $0.56 |
| **Total** | **14** | **$4.27** |

By row: bug $3.10 (it took every send-back), feature $1.16. Two direct `claude` calls to check how the CLI counts usage across `--resume` cost about $0.90 more.

## Bugs found and fixed

Each fix has a regression test.

1. **A Review or Test commit stayed local.** Their briefs say "fix small problems and commit", but only Develop and Fix pushed. Fix: every phase that may commit pushes (`pushes_after`); cleanup does not, so it cannot bring back a merged branch. Test: `review_and_test_push_their_commits_too`.
2. **Human review turning red was not in the history.** `settle` changed the status without a record. Fix: `settle_all` records it, by `pabrica`. Test: `human_review_turning_red_is_in_the_history`.
3. **Sending back Test left Human review red** while Test ran again. Fix: reopening Review or Test also requeues what follows. Test: `sending_back_test_takes_human_review_off_me_until_it_reruns`.
4. **No notification after a rerun.** When Human review turned red again, its notification stayed cleared. Fix: a needs-me notification with the same key is shown again. Same test.
5. **Usage baseline after a restart.** It was in memory only. Now it is in the store (`StoreBaselines`, kv `usage.baseline.<claude id>`). The run also showed that a killed `claude` process saves no totals, so its resume starts lower. The baseline is now saved only when a process exits on its own. Tests: `a_resume_after_a_restart_counts_only_new_usage`, `a_resumed_session_counts_only_new_usage`.
   - Claude Code 2.1.351 sends per-turn numbers (`model_usage_since_last_result`), which pabrica prefers, so the baseline is only a fallback for older CLIs.

Also done in this pass: agent process ids are registered for the API server (`SessionHandle::pid`, `AgentProcesses`; test `an_agent_process_is_registered_while_it_runs`), and the engine answers `image.get` (test `image_get_fetches_through_the_provider`).

## Still rough

- **The ancestry check does not hold under Git Bash (API stream).** With pids registered, the agent's token-less `board.get` still returned the whole board. Git Bash runs each command through a short-lived fork, so `pabrica.exe`'s parent process is already gone and the walk never reaches `claude.exe`. Checked by hand: `env.exe`'s parent pid no longer exists. A Windows job object per agent process would close this. The permission card still stops it in practice. **Fixed in 41fc5ff:** each agent and chat now runs in its own Windows job object, and the server checks job membership (`IsProcessInJob`) before the parent walk, so an orphan inside an agent's job is refused without a token. Linux uses the process group; a child that calls `setsid` can still escape there.
- **Chats are not registered.** Chat sessions get no session id or token. Registering their pids would make the server refuse every chat call. They need their own token and a chat rule in the engine first.
- **`session.list` after a restart** shows only each task's latest session. Older transcripts still open by id.
- **Review is not a `writes_worktree` kind** in core, though it may commit. The pipeline order keeps it safe today.
