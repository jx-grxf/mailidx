mod cli;
mod clients;
mod config;
mod emlx;
mod extract;
mod fts;
mod ical;
mod script;
mod setup;
mod signature;
mod standalone;
mod store;
mod time;
mod tools;
mod undo;
mod update;
mod waiting;

use std::io::IsTerminal;

use anyhow::Result;
use rmcp::ServiceExt;

const HELP: &str = "mailidx — fast Apple Mail MCP server

Usage:
  mailidx                 run the MCP server on stdio (what MCP clients call)
  mailidx setup           check permissions and add mailidx to your coding agents
  mailidx index           update the full-text index and print stats
  mailidx index --rebuild rebuild the index from scratch
  mailidx search <query>  search from the terminal (--json or a pipe gives JSON lines)
  mailidx status [--json] version, update, Mail and index state, settings
  mailidx update [--check] install the latest release (--check only looks)
  mailidx config          show settings; also: get <key>, set <key> <value>, unset <key>, path
  mailidx doctor          check permissions and paths
  mailidx --version
";

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // Typed by a person: the server would only sit there waiting for a client.
        None if std::io::stdin().is_terminal() => {
            print!("{HELP}");
            Ok(())
        }
        None | Some("serve") => serve().await,
        Some("index") => index(args.iter().any(|a| a == "--rebuild")),
        Some("search") => cli::search(&args[1..]),
        Some("doctor") => setup::doctor(args.iter().any(|a| a == "--standalone")).await,
        Some("can-read") => std::process::exit(if store::Store::open().is_ok() { 0 } else { 1 }),
        Some("setup") => setup::setup().await,
        Some("status") => cli::status(args.iter().any(|a| a == "--json")),
        Some("update") => cli::update(args.iter().any(|a| a == "--check")),
        Some("config") => cli::config(&args[1..]),
        Some("-V" | "--version" | "version") => {
            println!("mailidx {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown command '{other}'\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

async fn serve() -> Result<()> {
    let index = fts::Index::open()?;
    let store = match store::Store::open() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mailidx: {e:#}");
            let service = waiting::Waiting::new().serve(rmcp::transport::stdio()).await?;
            service.waiting().await?;
            return Ok(());
        }
    };
    let server = tools::Server::new(store, index);
    server.warm_up();
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

fn index(rebuild: bool) -> Result<()> {
    let mut idx = fts::Index::open()?;
    let mut store = store::Store::open()?;
    let stats = if rebuild { idx.rebuild(&mut store)? } else { idx.sync(&mut store)? };
    cli::index_report(&stats, &idx.status()?)
}
