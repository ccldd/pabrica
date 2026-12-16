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
