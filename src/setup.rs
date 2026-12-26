use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};

use crate::cli::{Paint, accounts_table, home_short, thousands};
use crate::{fts, script, store};

const FULL_DISK_ACCESS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const AUTOMATION: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
const ACCESSIBILITY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

enum State {
    Ok(String),
    /// Nothing is wrong, but it could not be looked at now.
    Unknown(String),
    Bad { why: String, fix: &'static str, pane: Option<&'static str> },
}

struct Check {
    name: &'static str,
    state: State,
}

async fn checks() -> Vec<Check> {
    let mail = match store::Store::open().and_then(|s| Ok((s.fingerprint()?.1, s.mailboxes().len()))) {
        Ok((n, boxes)) => State::Ok(format!("{} messages in {boxes} mailboxes", thousands(n))),
        Err(e) => State::Bad {
            why: format!("{e:#}"),
            fix: "Turn on Full Disk Access for this terminal and for the app that will start mailidx, then restart it.",
            pane: Some(FULL_DISK_ACCESS),
        },
    };
    let index = match fts::Index::open().and_then(|i| i.status()) {
        Ok(s) if s.documents == 0 => State::Ok("empty, filled on first use".into()),
        Ok(s) => State::Ok(format!("{} messages searchable", thousands(s.documents))),
        Err(e) => State::Bad { why: format!("{e:#}"), fix: "Run `mailidx index --rebuild`.", pane: None },
    };
    let automation = if script::mail_running().await {
        match script::account_addresses().await {
            Ok(a) => State::Ok(format!("{} accounts answer", a.len())),
            Err(e) => State::Bad {
                why: format!("{e:#}"),
                fix: "Allow this terminal to control Mail under Automation. Needed to change and write mail.",
                pane: Some(AUTOMATION),
            },
        }
    } else {
        State::Unknown("Mail is not running, so this was not checked".into())
    };
    let accessibility = match script::accessibility().await {
        Ok(true) => State::Ok("text can be pasted into Mail's compose window".into()),
        Ok(false) => State::Bad {
            why: "off for this app".into(),
            fix: "Turn on Accessibility for this terminal and for the app that will start mailidx. Needed only to write mail.",
            pane: Some(ACCESSIBILITY),
        },
        Err(e) => State::Unknown(format!("{e:#}")),
    };
    vec![
        Check { name: "Read mail", state: mail },
        Check { name: "Search index", state: index },
        Check { name: "Change mail", state: automation },
        Check { name: "Write mail", state: accessibility },
    ]
}

fn print_checks(p: &Paint, checks: &[Check]) {
    for c in checks {
        let name = format!("{:<13}", c.name);
        match &c.state {
            State::Ok(s) => println!("  {} {name} {}", p.ok("✓"), p.dim(s)),
            State::Unknown(s) => println!("  {} {name} {}", p.warn("?"), p.dim(s)),
            State::Bad { why, fix, .. } => {
                println!("  {} {name} {why}", p.bad("✗"));
                println!("    {:<13} {fix}", "");
            }
        }
    }
}

pub async fn doctor() -> Result<()> {
    let p = Paint::new();
    println!();
    let checks = checks().await;
    print_checks(&p, &checks);
    println!();
    if checks.iter().any(|c| matches!(c.state, State::Bad { .. })) {
        std::process::exit(1);
    }
    Ok(())
}

enum Client {
    /// Registers through the client's own command: program, arguments to look, arguments to add.
    Cli { name: &'static str, program: &'static str, get: Vec<String>, add: Vec<String> },
    Json { name: &'static str, path: PathBuf },
}

impl Client {
    fn name(&self) -> &'static str {
        match self {
            Client::Cli { name, .. } | Client::Json { name, .. } => name,
        }
    }

    fn registered(&self) -> bool {
        match self {
            Client::Cli { program, get, .. } => run(program, get).is_ok(),
            Client::Json { path, .. } => {
                read_json(path).is_ok_and(|v| v.pointer("/mcpServers/mail").is_some() || v.pointer("/mcpServers/mailidx").is_some())
            }
        }
    }

    fn register(&self, bin: &str) -> Result<()> {
        match self {
            Client::Cli { program, add, .. } => run(program, add),
            Client::Json { path, .. } => add_to_json(path, bin),
        }
    }
}

fn run(program: &str, args: &[String]) -> Result<()> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().with_context(|| format!("cannot run {program}"))?;
    if !out.status.success() {
        return Err(anyhow!("{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

fn clients(home: &Path, bin: &str) -> Vec<Client> {
    let words = |s: &str| s.split(' ').map(String::from).chain([bin.to_string()]).collect::<Vec<_>>();
    let get = || ["mcp", "get", "mail"].map(String::from).to_vec();
    let mut out = Vec::new();
    if on_path("claude") {
        out.push(Client::Cli { name: "Claude Code", program: "claude", get: get(), add: words("mcp add --scope user mail --") });
    }
    if on_path("codex") {
        out.push(Client::Cli { name: "Codex", program: "codex", get: get(), add: words("mcp add mail --") });
    }
    for (name, dir, file) in [
        ("Claude Desktop", "Library/Application Support/Claude", "claude_desktop_config.json"),
        ("Cursor", ".cursor", "mcp.json"),
    ] {
        if home.join(dir).is_dir() {
            out.push(Client::Json { name, path: home.join(dir).join(file) });
        }
    }
    out
}

fn read_json(path: &Path) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(s) if s.trim().is_empty() => Ok(json!({})),
        Ok(s) => serde_json::from_str(&s).with_context(|| format!("{} is not plain JSON; add mailidx by hand", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

/// The file belongs to another app and may hold other servers' keys: keep everything, leave a copy.
fn add_to_json(path: &Path, bin: &str) -> Result<()> {
    let mut v = read_json(path)?;
    let servers = v
        .as_object_mut()
        .ok_or_else(|| anyhow!("{} has an unexpected layout", path.display()))?
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    servers
        .as_object_mut()
        .ok_or_else(|| anyhow!("mcpServers in {} is not an object", path.display()))?
        .insert("mail".into(), json!({ "command": bin, "args": [] }));
    let new = path.with_extension("json.mailidx-new");
    if path.exists() {
        std::fs::copy(path, path.with_extension("json.before-mailidx"))?;
        // Copied first, so the new file keeps the old one's permissions.
        std::fs::copy(path, &new)?;
    }
    std::fs::write(&new, serde_json::to_string_pretty(&v)? + "\n")?;
    std::fs::rename(&new, path)?;
    Ok(())
}

fn ask(question: &str) -> Result<bool> {
    print!("  {question} [Y/n] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    // Ctrl-D is not a yes.
    if std::io::stdin().read_line(&mut line)? == 0 {
        println!();
        return Ok(false);
    }
    Ok(matches!(line.trim().to_lowercase().as_str(), "" | "y" | "yes" | "j" | "ja"))
}

pub async fn setup() -> Result<()> {
    let p = Paint::new();
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    println!("\n  {}\n", p.bold("1  Permissions"));
    let mut state = checks().await;
    print_checks(&p, &state);
    if interactive {
        for c in &state {
            if let State::Bad { pane: Some(pane), .. } = &c.state
                && ask(&format!("Open System Settings for \"{}\"?", c.name))?
            {
                Command::new("/usr/bin/open").arg(pane).status()?;
                ask("Press Return when it is switched on.")?;
            }
        }
        if state.iter().any(|c| matches!(c.state, State::Bad { .. })) {
            state = checks().await;
            println!();
            print_checks(&p, &state);
        }
    }
    if matches!(state[0].state, State::Bad { .. }) {
        println!("\n  mailidx cannot read mail yet. Give the access above, restart the terminal and run `mailidx setup` again.\n");
        std::process::exit(1);
    }

    println!("\n  {}\n", p.bold("2  Mail"));
    let mut s = store::Store::open()?;
    let stats = fts::Index::open()?.sync(&mut s)?;
    accounts_table(&p, &s.accounts());
    println!("  {} {}", p.ok("✓"), p.dim(&format!("search index is up to date ({} ms)", stats.ms)));

    println!("\n  {}\n", p.bold("3  Apps"));
    let exe = std::env::current_exe()?;
    let bin = stable_path(&exe).display().to_string();
    let home = PathBuf::from(std::env::var("HOME").context("HOME not set")?);
    let found = clients(&home, &bin);
    if found.is_empty() {
        println!("  No MCP client found. Add this command as a stdio server: {}", home_short(&bin));
    }
    let mut added = false;
    for c in &found {
        if c.registered() {
            println!("  {} {:<15} {}", p.ok("✓"), c.name(), p.dim("already has a mail server"));
        } else if !interactive {
            println!("  - {:<15} {}", c.name(), p.dim("not set up; run `mailidx setup` in a terminal"));
        } else if ask(&format!("Add mailidx to {}?", c.name()))? {
            match c.register(&bin) {
                Ok(()) => {
                    added = true;
                    println!("  {} {}", p.ok("✓"), c.name());
                }
                Err(e) => println!("  {} {}: {e:#}", p.bad("✗"), c.name()),
            }
        }
    }
    if added {
        println!("\n  Restart those apps, then ask: \"What is new in my inbox?\"");
    }
    println!();
    Ok(())
}

/// Homebrew's versioned folder disappears with the next upgrade; its link in bin stays.
fn stable_path(exe: &Path) -> PathBuf {
    let s = exe.to_string_lossy();
    match s.split_once("/Cellar/") {
        Some((prefix, _)) => Path::new(prefix).join("bin/mailidx"),
        None => exe.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_itself_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("mailidx-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("mcp.json");
        let before = r#"{"theme":"dark","mcpServers":{"zeta":{"command":"z","env":{"KEY":"1"}},"alpha":{"command":"a"}}}"#;
        std::fs::write(&f, before).unwrap();
        add_to_json(&f, "/x/mailidx").unwrap();
        let after = std::fs::read_to_string(&f).unwrap();
        let v: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(v["mcpServers"]["mail"]["command"], "/x/mailidx");
        assert_eq!(v["mcpServers"]["zeta"]["env"]["KEY"], "1");
        assert!(after.find("theme") < after.find("zeta") && after.find("zeta") < after.find("alpha"));
        assert_eq!(std::fs::read_to_string(dir.join("mcp.json.before-mailidx")).unwrap(), before);

        std::fs::write(&f, "{ // comment\n}").unwrap();
        assert!(add_to_json(&f, "/x/mailidx").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{ // comment\n}");
    }

    #[test]
    fn homebrew_path_survives_upgrades() {
        assert_eq!(stable_path(Path::new("/opt/homebrew/Cellar/mailidx/0.4.0/bin/mailidx")), Path::new("/opt/homebrew/bin/mailidx"));
        assert_eq!(stable_path(Path::new("/Users/a/.local/bin/mailidx")), Path::new("/Users/a/.local/bin/mailidx"));
    }
}
