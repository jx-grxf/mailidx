use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::cli::{Paint, Spinner, accounts_table, home_short, thousands};
use crate::clients::{self, Client, DESKTOP};
use crate::{fts, script, standalone, store};

const FULL_DISK_ACCESS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const AUTOMATION: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
const ACCESSIBILITY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

enum State {
    Ok(String),
    /// Nothing is wrong, but it could not be looked at now.
    Unknown(String),
    Bad { why: String, fix: String, pane: Option<&'static str> },
}

struct Check {
    name: &'static str,
    state: State,
}

/// Prints each result as it comes. `standalone` is mailidx started without its parent's
/// permissions, so the access is its own.
async fn checks(p: &Paint, standalone: bool) -> Vec<Check> {
    let (this, who) =
        if standalone { ("mailidx", "mailidx") } else { ("this terminal", "this terminal and for the app that will start mailidx") };
    let mut out = Vec::new();
    let mut done = |spinner: Spinner, name, state| {
        drop(spinner);
        let c = Check { name, state };
        print_check(p, &c);
        out.push(c);
    };

    let sp = Spinner::new("Reading Mail's files");
    let mail = match store::Store::open().and_then(|s| Ok((s.fingerprint()?.1, s.mailboxes().len()))) {
        Ok((n, boxes)) => State::Ok(format!("{} messages in {boxes} mailboxes", thousands(n))),
        Err(e) => State::Bad {
            why: format!("{e:#}"),
            fix: format!("Turn on Full Disk Access for {who}, then restart it."),
            pane: Some(FULL_DISK_ACCESS),
        },
    };
    done(sp, "Read mail", mail);

    let sp = Spinner::new("Opening the search index");
    let index = match fts::Index::open().and_then(|i| i.status()) {
        Ok(s) if s.documents == 0 => State::Ok("empty, filled on first use".into()),
        Ok(s) => State::Ok(format!("{} messages searchable", thousands(s.documents))),
        Err(e) => State::Bad { why: format!("{e:#}"), fix: "Run `mailidx index --rebuild`.".into(), pane: None },
    };
    done(sp, "Search index", index);

    let sp = Spinner::new("Asking Mail (macOS may want your permission)");
    let automation = if script::mail_running().await {
        match script::account_addresses().await {
            Ok(a) => State::Ok(format!("{} accounts answer", a.len())),
            Err(e) => State::Bad {
                why: format!("{e:#}"),
                fix: format!("Allow {this} to control Mail under Automation. Needed to change and write mail."),
                pane: Some(AUTOMATION),
            },
        }
    } else {
        State::Unknown("Mail is not running, so this was not checked".into())
    };
    done(sp, "Change mail", automation);

    let sp = Spinner::new("Checking Accessibility");
    let accessibility = match script::accessibility().await {
        Ok(true) => State::Ok("text can be pasted into Mail's compose window".into()),
        Ok(false) => State::Bad {
            why: "off for this app".into(),
            fix: format!("Turn on Accessibility for {who}. Needed only to write mail."),
            pane: Some(ACCESSIBILITY),
        },
        Err(e) => State::Unknown(format!("{e:#}")),
    };
    done(sp, "Write mail", accessibility);
    out
}

fn print_check(p: &Paint, c: &Check) {
    let name = format!("{:<14}", c.name);
    match &c.state {
        State::Ok(s) => println!("  {} {name} {}", p.ok("✓"), p.dim(s)),
        State::Unknown(s) => println!("  {} {name} {}", p.warn("?"), p.dim(s)),
        State::Bad { why, fix, .. } => {
            println!("  {} {name} {why}", p.bad("✗"));
            println!("    {:<14} {fix}", "");
        }
    }
}

pub async fn doctor(standalone: bool) -> Result<()> {
    let p = Paint::new();
    println!();
    let mut checks = checks(&p, standalone).await;
    if !standalone && desktop_registered() {
        let c = Check { name: DESKTOP, state: desktop_reads(&std::env::current_exe()?) };
        print_check(&p, &c);
        checks.push(c);
    }
    println!();
    if checks.iter().any(|c| matches!(c.state, State::Bad { .. })) {
        std::process::exit(1);
    }
    Ok(())
}

fn desktop_registered() -> bool {
    std::env::var("HOME").is_ok_and(|h| clients::installed(Path::new(&h)).iter().any(|c| c.name == DESKTOP && c.registered()))
}

fn desktop_reads(exe: &Path) -> State {
    let _spinner = Spinner::new("Starting mailidx the way Claude Desktop does");
    match standalone::run(exe, &["can-read"]) {
        Ok(true) => State::Ok("mailidx can read mail there".into()),
        Ok(false) => State::Bad {
            why: "mailidx cannot read mail there".into(),
            fix: "Claude Desktop does not pass its own access on. Turn on Full Disk Access for mailidx itself; `mailidx setup` helps.".into(),
            pane: Some(FULL_DISK_ACCESS),
        },
        Err(e) => State::Unknown(format!("{e:#}")),
    }
}

/// The binary is not an app, so System Settings never lists it by itself: it has to be dropped in.
fn desktop_access(p: &Paint, exe: &Path) -> Result<()> {
    println!("\n  {}\n", p.bold("4  Claude Desktop"));
    if matches!(desktop_reads(exe), State::Bad { .. }) {
        println!("  Claude Desktop does not pass its own access on, so mailidx needs Full Disk Access itself.");
        println!("  Drag the file mailidx from Finder into the list and switch it on:");
        println!("  {}\n", exe.display());
        println!("  macOS warns that mailidx could then read everything on this Mac. It has no smaller permission for mail;");
        println!("  mailidx opens only Mail's files, its own index and settings, and files you attach or save.\n");
        if ask("Open System Settings and Finder?")? {
            Command::new("/usr/bin/open").arg(FULL_DISK_ACCESS).status()?;
            Command::new("/usr/bin/open").arg("-R").arg(exe).status()?;
            ask("Press Return when it is switched on.")?;
        }
    }
    let state = desktop_reads(exe);
    let reads = matches!(state, State::Ok(_));
    print_check(p, &Check { name: "Read mail", state });
    if reads && ask("Check writing mail too? macOS may ask whether mailidx may control Mail.")? {
        standalone::run(exe, &["doctor", "--standalone"])?;
    }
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

#[derive(PartialEq)]
enum Choice {
    All,
    Each,
    None,
}

fn choose(n: usize) -> Result<Choice> {
    if n == 1 {
        return Ok(Choice::Each);
    }
    print!("  Add mailidx to all {n}? [Y]es / [n]o / [c]hoose ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        println!();
        return Ok(Choice::None);
    }
    Ok(match line.trim().to_lowercase().as_str() {
        "" | "y" | "yes" | "j" | "ja" => Choice::All,
        "c" | "choose" => Choice::Each,
        _ => Choice::None,
    })
}

pub async fn setup() -> Result<()> {
    let p = Paint::new();
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    println!("\n  {}\n", p.bold("1  Permissions"));
    let mut state = checks(&p, false).await;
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
            println!();
            state = checks(&p, false).await;
        }
    }
    if matches!(state[0].state, State::Bad { .. }) {
        println!("\n  mailidx cannot read mail yet. Give the access above, restart the terminal and run `mailidx setup` again.\n");
        std::process::exit(1);
    }

    println!("\n  {}\n", p.bold("2  Mail"));
    let mut s = store::Store::open()?;
    let sp = Spinner::new("Indexing new mail (the first time takes a moment)");
    let stats = fts::Index::open()?.sync(&mut s)?;
    drop(sp);
    accounts_table(&p, &s.accounts());
    println!("  {} {}", p.ok("✓"), p.dim(&format!("search index is up to date ({} ms)", stats.ms)));

    println!("\n  {}\n", p.bold("3  Apps"));
    let exe = std::env::current_exe()?;
    let bin = stable_path(&exe).display().to_string();
    let home = PathBuf::from(std::env::var("HOME").context("HOME not set")?);
    let found = clients::installed(&home);
    if found.is_empty() {
        println!("  No MCP client found. Add this command as a stdio server: {}", home_short(&bin));
    }
    let (have, missing): (Vec<&Client>, Vec<&Client>) = found.iter().partition(|c| c.registered());
    for c in &have {
        println!("  {} {:<20} {}", p.ok("✓"), c.name, p.dim("already has a mail server"));
    }
    for c in &missing {
        println!("  {} {:<20} {}", p.dim("○"), c.name, p.dim("installed, without mailidx"));
    }
    let mut added = Vec::new();
    if !missing.is_empty() && !interactive {
        println!("\n  Run `mailidx setup` in a terminal to add it.");
    } else if !missing.is_empty() {
        println!();
        let choice = choose(missing.len())?;
        for c in missing {
            if choice == Choice::None || (choice == Choice::Each && !ask(&format!("Add mailidx to {}?", c.name))?) {
                continue;
            }
            let sp = Spinner::new(&format!("Adding mailidx to {}", c.name));
            let result = c.register(&bin);
            drop(sp);
            match result {
                Ok(()) => {
                    println!("  {} {:<20} {}", p.ok("✓"), c.name, p.dim("added"));
                    added.push(c);
                }
                Err(e) => println!("  {} {:<20} {e:#}", p.bad("✗"), c.name),
            }
        }
    }
    if interactive && found.iter().any(|c| c.name == DESKTOP && c.registered()) {
        desktop_access(&p, &exe)?;
    }
    if added.iter().any(|c| c.app && c.name != DESKTOP) {
        println!("\n  An app with its own window needs Full Disk Access as well. If it is missing, mailidx says so there.");
    }
    if !added.is_empty() {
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
    fn homebrew_path_survives_upgrades() {
        assert_eq!(stable_path(Path::new("/opt/homebrew/Cellar/mailidx/0.4.0/bin/mailidx")), Path::new("/opt/homebrew/bin/mailidx"));
        assert_eq!(stable_path(Path::new("/Users/a/.local/bin/mailidx")), Path::new("/Users/a/.local/bin/mailidx"));
    }
}
