use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "pabrica", version, about)]
struct Cli {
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
    match Cli::parse().command.unwrap_or(Command::Gui) {
        Command::Gui => {
            // TODO(S8): start the real engine (store, config, providers, driver) on a tokio
            // runtime, serve the API socket, and pass its handle here instead.
            let engine = pabrica_core::fixtures::FakeEngine::start();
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
