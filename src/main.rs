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
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command.unwrap_or(Command::Gui) {
        Command::Gui => pabrica_ui::run(pabrica_core::sample::board()),
    }
    Ok(())
}
