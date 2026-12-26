use std::io::IsTerminal;

use anyhow::{Result, bail};
use serde_json::json;

use crate::config::{self, Config, KEYS};
use crate::{fts, store, update};

pub struct Paint(bool);

impl Paint {
    pub fn new() -> Paint {
        Paint(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none())
    }
    fn wrap(&self, code: &str, s: &str) -> String {
        if self.0 { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
    }
    pub fn ok(&self, s: &str) -> String {
        self.wrap("32", s)
    }
    pub fn warn(&self, s: &str) -> String {
        self.wrap("33", s)
    }
    pub fn bad(&self, s: &str) -> String {
        self.wrap("31", s)
    }
    pub fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    pub fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
}

/// Shows that something is going on until it is dropped. Silent when the output is not a terminal.
pub struct Spinner(Option<(std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>)>);

impl Spinner {
    pub fn new(label: &str) -> Spinner {
        if !std::io::stdout().is_terminal() {
            return Spinner(None);
        }
        let label = format!("{}…", Paint::new().dim(label));
        let (stop, stopped) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            use std::io::Write;
            let mut out = std::io::stdout();
            for frame in "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".chars().cycle() {
                let _ = write!(out, "\r\x1b[2K  {frame} {label}");
                let _ = out.flush();
                if stopped.recv_timeout(std::time::Duration::from_millis(80)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
            let _ = write!(out, "\r\x1b[2K");
            let _ = out.flush();
        });
        Spinner(Some((stop, thread)))
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.0.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
    }
}

fn ago(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(ts);
    match (now - ts).max(0) {
        s if s < 90 => "just now".into(),
        s if s < 5400 => format!("{} min ago", s / 60),
        s if s < 172_800 => format!("{} h ago", s / 3600),
        s => format!("{} days ago", s / 86_400),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

pub fn home_short(p: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p.to_string(),
    }
}

pub fn status(as_json: bool) -> Result<()> {
    let cfg = Config::load();
    let cfg_ok = cfg.as_ref().map(|c| c.clone()).unwrap_or_default();
    let upd = if cfg_ok.update_check { update::check(false).map_err(|e| format!("{e:#}")) } else { Err("off".into()) };
    let st = store::Store::open();
    let idx = fts::Index::open().and_then(|i| i.status());
    let bin = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();

    if as_json {
        let out = json!({
            "version": update::CURRENT,
            "binary": bin,
            "update": match &upd {
                Ok(u) => json!(u),
                Err(e) => json!({ "error": e }),
            },
            "mail": match &st {
                Ok(s) => json!({
                    "root": s.mail_root.display().to_string(),
                    "accounts": s.accounts().iter().map(|a| json!({"name": a.name, "messages": a.messages, "unread": a.unread})).collect::<Vec<_>>(),
                    "mailboxes": s.mailboxes().len(),
                    "hidden_mailboxes": s.hidden_mailbox_count(),
                }),
                Err(e) => json!({ "error": format!("{e:#}") }),
            },
            "index": match &idx {
                Ok(i) => json!(i),
                Err(e) => json!({ "error": format!("{e:#}") }),
            },
            "config": {
                "path": config::path()?.display().to_string(),
                "settings": cfg_ok,
                "error": cfg.as_ref().err().map(|e| format!("{e:#}")),
            },
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    let p = Paint::new();
    let update = match &upd {
        Ok(u) if u.available => p.warn(&format!("↑ {} available, run `mailidx update`", u.latest)),
        Ok(u) => p.dim(&format!("✓ up to date, checked {}", ago(u.checked_at))),
        Err(e) if e == "off" => p.dim("update check off"),
        Err(e) => p.bad(&format!("✗ update check failed: {e}")),
    };
    println!("\n  {}  {update}\n", p.bold(&format!("mailidx {}", update::CURRENT)));

    let row = |label: &str, value: String| println!("  {}{value}", p.dim(&format!("{label:<10}")));
    match &st {
        Ok(s) => {
            accounts_table(&p, &s.accounts());
            let hidden = s.hidden_mailbox_count();
            let hidden = if hidden > 0 { format!(", {hidden} hidden") } else { String::new() };
            row(
                "Mail",
                format!(
                    "{} mailboxes{hidden}  {}",
                    s.mailboxes().len(),
                    p.dim(&home_short(&s.mail_root.display().to_string()))
                ),
            );
        }
        Err(e) => row("Mail", p.bad(&format!("✗ {e:#}"))),
    }
    match &idx {
        Ok(i) => {
            row(
                "Index",
                format!(
                    "{} messages, {}  {}",
                    thousands(i.documents),
                    mb(i.size_bytes),
                    p.dim(&home_short(&i.path))
                ),
            );
            if i.without_body > 0 {
                row("", p.warn(&format!("! {} without body, not downloaded by Mail yet", thousands(i.without_body))));
            }
        }
        Err(e) => row("Index", p.bad(&format!("✗ {e:#}"))),
    }
    row("Binary", p.dim(&home_short(&bin)));
    match &cfg {
        Ok(c) => {
            row("Settings", p.dim(&home_short(&config::path()?.display().to_string())));
            let defaults = Config::default();
            for (k, _) in KEYS {
                let v = c.get(k)?;
                if v != defaults.get(k)? {
                    row("", format!("{k} = {v}"));
                }
            }
        }
        Err(e) => row("Settings", p.bad(&format!("✗ {e:#}"))),
    }
    println!();
    Ok(())
}

pub fn accounts_table(p: &Paint, accounts: &[store::Account]) {
    let used: Vec<_> = accounts.iter().filter(|a| a.messages > 0).collect();
    if used.is_empty() {
        println!("  {}\n", p.dim("No mail on this Mac yet."));
        return;
    }
    let w = used.iter().map(|a| a.name.chars().count()).max().unwrap_or(0).max(12);
    println!("  {}", p.dim(&format!("{:<w$}  {:>8}  {:>8}  {:>10}", "Account", "Inbox", "Unread", "All mail")));
    let line = |name: &str, inbox: i64, unread: i64, all: i64| {
        let n = format!("{:>8}", thousands(unread));
        format!(
            "  {name:<w$}  {:>8}  {}  {:>10}",
            thousands(inbox),
            if unread > 0 { p.bold(&n) } else { p.dim(&n) },
            thousands(all)
        )
    };
    for a in &used {
        println!("{}", line(&a.name, a.inbox, a.inbox_unread, a.messages));
    }
    if used.len() > 1 {
        let sum = |f: fn(&store::Account) -> i64| used.iter().map(|a| f(a)).sum::<i64>();
        println!("  {}", p.dim(&"─".repeat(w + 32)));
        println!("{}", line("Total", sum(|a| a.inbox), sum(|a| a.inbox_unread), sum(|a| a.messages)));
    }
    println!();
}

pub fn thousands(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Readable in a terminal, JSON lines in a pipe or with `--json`.
pub fn search(args: &[String]) -> Result<()> {
    let as_json = args.iter().any(|a| a == "--json") || !std::io::stdout().is_terminal();
    let q = args.iter().filter(|a| *a != "--json").cloned().collect::<Vec<_>>().join(" ");
    let t0 = std::time::Instant::now();
    let mut idx = fts::Index::open()?;
    let mut store = store::Store::open()?;
    idx.sync(&mut store)?;
    let hits = idx.search(&q, false, false)?;
    let total = hits.len();
    let found = store.rows(&hits[..total.min(50)])?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let p = Paint::new();
    if !as_json {
        println!();
    }
    for r in &found {
        if as_json {
            println!("{}", serde_json::to_string(r)?);
            continue;
        }
        let subject = if r.subject.trim().is_empty() { "(no subject)" } else { r.subject.trim() };
        let unread = if r.read { " " } else { "●" };
        println!("  {unread} {}", p.bold(&store::truncate_chars(subject, 90)));
        let day = r.date.get(..10).unwrap_or(&r.date);
        println!("    {}", p.dim(&format!("{day}  {}  {} / {}  #{}", r.from, r.account, r.mailbox, r.id)));
    }
    let shown = if total > found.len() { format!(", showing the best {}", found.len()) } else { String::new() };
    eprintln!(
        "{}{} {}{shown} in {ms:.1} ms",
        if as_json || total == 0 { "" } else { "\n  " },
        thousands(total as i64),
        if total == 1 { "hit" } else { "hits" }
    );
    Ok(())
}

/// Readable in a terminal, JSON in a pipe.
pub fn index_report(stats: &fts::SyncStats, idx: &fts::IndexStatus) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        println!("{}", serde_json::to_string_pretty(&json!({ "sync": stats, "index": idx }))?);
        return Ok(());
    }
    let p = Paint::new();
    println!(
        "\n  {} {} messages searchable, {} {}\n",
        p.ok("✓"),
        thousands(idx.documents),
        mb(idx.size_bytes),
        p.dim(&format!("({} ms)", stats.ms))
    );
    Ok(())
}

pub fn update(check_only: bool) -> Result<()> {
    let p = Paint::new();
    let u = update::check(true)?;
    if !u.available {
        println!("{} mailidx {} is the latest release.", p.ok("✓"), u.current);
        return Ok(());
    }
    println!("mailidx {} is available (installed: {}).", p.bold(&u.latest), u.current);
    println!("  {}", p.dim(&u.release_url));
    if check_only {
        println!("Run `mailidx update` to install it.");
        return Ok(());
    }
    if std::env::current_exe().and_then(|e| e.canonicalize()).is_ok_and(|e| e.to_string_lossy().contains("/Cellar/")) {
        println!("Homebrew installed this copy. Run `brew upgrade mailidx`.");
        return Ok(());
    }
    let path = update::install(&u.latest)?;
    println!("{} Installed mailidx {} to {}", p.ok("✓"), u.latest, home_short(&path.display().to_string()));
    println!("Reconnect mailidx in your MCP client to load it (Claude Code: /mcp → mail → Reconnect).");
    Ok(())
}

pub fn config(args: &[String]) -> Result<()> {
    let p = Paint::new();
    let restart = || println!("{}", p.dim("Reconnect mailidx in your MCP client to apply it."));
    match args.first().map(String::as_str) {
        None | Some("show") | Some("list") => {
            let c = Config::load()?;
            println!("\n  {}\n", p.dim(&home_short(&config::path()?.display().to_string())));
            let defaults = Config::default();
            for (k, help) in KEYS {
                let v = c.get(k)?;
                let changed = v != defaults.get(k)?;
                let shown = format!("{:<12}", if v.is_empty() { "none" } else { &v });
                println!("  {k:<17} {}  {}", if changed { p.bold(&shown) } else { shown }, p.dim(help));
            }
            println!();
        }
        Some("path") => println!("{}", config::path()?.display()),
        Some("get") => {
            let Some(k) = args.get(1) else { bail!("usage: mailidx config get <key>") };
            println!("{}", Config::load()?.get(k)?);
        }
        Some("set") => {
            let (Some(k), true) = (args.get(1), args.len() > 2) else {
                bail!("usage: mailidx config set <key> <value>")
            };
            let mut c = Config::load()?;
            c.set(k, &args[2..].join(" "))?;
            c.save()?;
            println!("{} {k} = {}", p.ok("✓"), c.get(k)?);
            restart();
        }
        Some("unset" | "reset") => {
            let Some(k) = args.get(1) else { bail!("usage: mailidx config unset <key>") };
            let mut c = Config::load()?;
            c.reset(k)?;
            c.save()?;
            println!("{} {k} = {}", p.ok("✓"), c.get(k)?);
            restart();
        }
        Some(other) => bail!("unknown config command '{other}' (show, get, set, unset, path)"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_thousands() {
        assert_eq!([0, 999, 1000, 1_234_567].map(super::thousands), ["0", "999", "1,000", "1,234,567"]);
    }
}
