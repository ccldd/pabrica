# pabrica

pabrica is a keyboard-first desktop board for your work. Claude Code agents pick up tasks from it, and it watches GitHub, GitLab and Azure DevOps for anything that needs you. It is one Rust executable built on [GPUI](https://gpui.rs).

- **Rows** are units of work: a feature, a bug, a PR to review, an Azure DevOps work item, or a personal item.
- **Tasks** are the cards. Columns are **Waiting**, **In progress** and **Closed**.
- **Red** cards need you. **Green** cards are `@claude` mentions that Claude has answered.
- **Agents** (architect, developer, reviewer, tester, and you) take tasks in priority order. Only you merge.

## Build and run

You need Rust (the version in `rust-toolchain.toml` installs itself) and the [`claude` CLI](https://code.claude.com) on your `PATH`.

1. Build: `cargo build --release`
2. Run: `target/release/pabrica`
3. Try it on demo data first: `target/release/pabrica --fake`

On Linux, install the GPUI libraries first:

```sh
sudo apt install build-essential pkg-config libfontconfig-dev libwayland-dev \
  libxkbcommon-dev libxcb1-dev libxkbcommon-x11-dev libvulkan1 libdbus-1-dev
```

## Set it up

1. Open **Settings** (`Ctrl+4`).
2. Add your repositories under **Repositories**.
3. Add your accounts under **GitHub**, **GitLab** or **Azure DevOps**. Paste a token and press **Test**.
4. Pick a model for each kind of work under **Models**.
5. Watch what Claude costs under **Usage**.

Settings live in a YAML file you can also edit by hand:

| What | Where |
|---|---|
| **Config** | `$XDG_CONFIG_HOME/pabrica/config.yaml` (default `~/.config/pabrica/config.yaml`, on every OS) |
| **Themes** | `~/.config/pabrica/themes/*.yaml` |
| **Data** | `$XDG_DATA_HOME/pabrica` (default `~/.local/share/pabrica`) |
| **Tokens** | Your OS keystore (Windows Credential Manager, macOS Keychain, Secret Service). Never the YAML file. |

## Keys

| Key | Does |
|---|---|
| `Ctrl+1` … `Ctrl+4` | Board, Todo, History, Settings |
| `Ctrl+K` | Search everything |
| `Ctrl+J` | Ask Claude about what is on screen |
| `?` | Show every shortcut |
| `h j k l` or arrows | Move across the board |
| `Enter` | Open the card |
| `n` / `t` | New row / new task |

You can change any key in `config.yaml` under `keymap`.

## Drive it from Claude (or a script)

pabrica has a command-line API instead of an MCP server. Any shell, including a Claude Code session, can read and change the board while the app runs:

```sh
pabrica api --list
pabrica api board.get '{"filter":{"blocked":true}}'
pabrica api row.create '{"title":"Fix login loop","kind":"bug"}'
pabrica api subscribe board
```

Every method, with an example, is in [`docs/api.md`](docs/api.md). Merging, marking a PR ready and approving permissions only work from the window.

## Project docs

- [`docs/PLAN.md`](docs/PLAN.md): architecture and crates
- [`docs/specs/`](docs/specs): one file per feature, with what is done
- [`docs/DECISIONS.md`](docs/DECISIONS.md): choices made and how to change them
- [`docs/REVIEW.md`](docs/REVIEW.md): code review findings and fixes
- [`docs/LOG.md`](docs/LOG.md): the build log

## Status

Early. The board, agents, integrations, settings, usage and API work and are tested. CI is ready in `.github/ci.yml.pending` but not switched on yet.
