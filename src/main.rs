use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "pabrica", version, about)]
struct Cli {
    /// Run on the in-memory demo engine instead of your real board.
    #[arg(long, global = true)]
    fake: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the desktop app (the default).
    Gui,
    /// Call the running app's control API, e.g. `pabrica api board.get '{"filter":{"blocked":true}}'`.
    Api {
        /// Method name, e.g. `row.create`. See `--list`.
        method: Option<String>,
        /// JSON params, or `-` to read them from stdin.
        params: Option<String>,
        /// Print every method with a one-line description.
        #[arg(long)]
        list: bool,
        /// Indent the JSON output.
        #[arg(long)]
        pretty: bool,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Gui) {
        Command::Gui => {
            let socket = pabrica_api::default_socket();
            // One app per user: a second launch brings the first one forward.
            if !cli.fake && pabrica_api::focus_running_app(&socket) {
                return Ok(());
            }
            // TODO(S0): once the root Cargo.toml depends on pabrica-orchestrator, use
            // `let app = pabrica_orchestrator::start_from_system()?; let engine = app.handle.clone();`
            // when `--fake` is off, and keep `app` alive until `run` returns.
            let engine = pabrica_core::fixtures::FakeEngine::start();
            if !cli.fake {
                pabrica_api::spawn_server(engine.clone(), &socket)?;
            }
            pabrica_ui::run(engine);
        }
        Command::Api {
            method,
            params,
            list,
            pretty,
        } => {
            let code = pabrica_api::run_cli(pabrica_api::ApiArgs {
                method,
                params,
                list,
                pretty,
            });
            std::process::exit(code);
        }
    }
    Ok(())
}
