mod cli;
mod config;
mod emlx;
mod extract;
mod fts;
mod ical;
mod script;
mod setup;
mod signature;
mod store;
mod time;
mod tools;
mod undo;
mod update;

use anyhow::Result;
use rmcp::ServiceExt;

const HELP: &str = "mailidx — fast Apple Mail MCP server

Usage:
  mailidx                 run the MCP server on stdio (what MCP clients call)
  mailidx setup           check permissions and add mailidx to Claude, Codex or Cursor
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
        None | Some("serve") => serve().await,
        Some("index") => index(args.iter().any(|a| a == "--rebuild")),
        Some("search") => cli::search(&args[1..]),
        Some("doctor") => setup::doctor().await,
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
    let store = store::Store::open()?;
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
