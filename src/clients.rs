use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value, json};

pub const DESKTOP: &str = "Claude Desktop";

/// An app or command that can start mailidx. Looking is always done in its settings file: asking
/// `claude mcp get` starts the server for a health check and takes seconds.
pub struct Client {
    pub name: &'static str,
    /// Has a window of its own, so the terminal's permissions do not reach mailidx there.
    pub app: bool,
    path: PathBuf,
    format: Format,
}

#[derive(Clone, Copy)]
enum Format {
    /// `mcpServers` with command and args.
    Plain,
    /// The same, plus the type and the tool list Copilot writes.
    Copilot,
    Opencode,
    /// Running sessions rewrite this file all the time, so only its own command may add to it.
    ClaudeCode,
    Codex,
}

struct Known {
    name: &'static str,
    programs: &'static [&'static str],
    apps: &'static [&'static str],
    /// A folder that also proves it is there, where the command may be hidden inside an app.
    folder: Option<&'static str>,
    file: &'static str,
    format: Format,
}

const KNOWN: &[Known] = &[
    Known { name: "Claude Code", programs: &["claude"], apps: &[], folder: None, file: ".claude.json", format: Format::ClaudeCode },
    Known {
        name: DESKTOP,
        programs: &[],
        apps: &["Claude"],
        folder: None,
        file: "Library/Application Support/Claude/claude_desktop_config.json",
        format: Format::Plain,
    },
    Known {
        name: "ChatGPT and Codex",
        programs: &["codex"],
        apps: &["Codex"],
        folder: Some(".codex"),
        file: ".codex/config.toml",
        format: Format::Codex,
    },
    Known { name: "Cursor", programs: &["cursor", "cursor-agent"], apps: &["Cursor"], folder: None, file: ".cursor/mcp.json", format: Format::Plain },
    Known {
        name: "VS Code and Copilot",
        programs: &["copilot", "code", "code-insiders"],
        apps: &["Visual Studio Code", "Visual Studio Code - Insiders"],
        folder: None,
        file: ".copilot/mcp-config.json",
        format: Format::Copilot,
    },
    Known {
        name: "Antigravity",
        programs: &["agy"],
        apps: &["Antigravity", "Antigravity IDE"],
        folder: None,
        file: ".gemini/config/mcp_config.json",
        format: Format::Plain,
    },
    Known { name: "Gemini CLI", programs: &["gemini"], apps: &[], folder: None, file: ".gemini/settings.json", format: Format::Plain },
    Known { name: "opencode", programs: &["opencode"], apps: &["OpenCode"], folder: None, file: ".config/opencode/opencode.json", format: Format::Opencode },
    Known { name: "Windsurf", programs: &["windsurf"], apps: &["Windsurf"], folder: None, file: ".codeium/windsurf/mcp_config.json", format: Format::Plain },
    Known { name: "Kiro", programs: &["kiro", "kiro-cli"], apps: &["Kiro"], folder: None, file: ".kiro/settings/mcp.json", format: Format::Plain },
    Known { name: "Factory Droid", programs: &["droid"], apps: &["Factory"], folder: None, file: ".factory/mcp.json", format: Format::Plain },
];

pub fn installed(home: &Path) -> Vec<Client> {
    KNOWN
        .iter()
        .filter(|k| {
            k.programs.iter().any(|p| on_path(p)) || has_app(home, k.apps) || k.folder.is_some_and(|f| home.join(f).is_dir())
        })
        .map(|k| {
            let base = match k.format {
                Format::ClaudeCode => std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
                Format::Codex => std::env::var_os("CODEX_HOME").map(PathBuf::from),
                Format::Copilot => std::env::var_os("COPILOT_HOME").map(PathBuf::from),
                _ => None,
            };
            let mut path = match (base, Path::new(k.file).file_name()) {
                (Some(dir), Some(file)) => dir.join(file),
                _ => home.join(k.file),
            };
            if matches!(k.format, Format::Opencode) && !path.exists() && path.with_extension("jsonc").exists() {
                path.set_extension("jsonc");
            }
            Client { name: k.name, app: !k.apps.is_empty(), path, format: k.format }
        })
        .collect()
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

fn has_app(home: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| {
        let bundle = format!("{n}.app");
        Path::new("/Applications").join(&bundle).is_dir() || home.join("Applications").join(&bundle).is_dir()
    })
}

impl Client {
    pub fn registered(&self) -> bool {
        let has = |v: &Value| v.get("mail").is_some() || v.get("mailidx").is_some();
        match self.format {
            Format::Codex => read_toml(&self.path)
                .is_ok_and(|t| t.get("mcp_servers").is_some_and(|s| s.get("mail").is_some() || s.get("mailidx").is_some())),
            Format::Opencode => read_json(&self.path).is_ok_and(|v| {
                v.get("mcp").is_some_and(|m| has(m) || m.get("servers").is_some_and(has))
            }),
            _ => read_json(&self.path).is_ok_and(|v| v.get("mcpServers").is_some_and(has)),
        }
    }

    pub fn register(&self, bin: &str) -> Result<()> {
        match self.format {
            Format::ClaudeCode => {
                let out = Command::new("claude")
                    .args(["mcp", "add", "--scope", "user", "mail", "--", bin])
                    .stdin(Stdio::null())
                    .output()
                    .context("cannot run claude")?;
                if !out.status.success() {
                    return Err(anyhow!("{}", String::from_utf8_lossy(&out.stderr).trim()));
                }
                Ok(())
            }
            Format::Codex => add_to_toml(&self.path, bin),
            Format::Plain => add_to_json(&self.path, &["mcpServers"], json!({ "command": bin, "args": [] })),
            Format::Copilot => {
                add_to_json(&self.path, &["mcpServers"], json!({ "type": "stdio", "command": bin, "args": [], "tools": ["*"] }))
            }
            Format::Opencode => {
                let keys: &[&str] = if opencode_nests(&read_json(&self.path)?) { &["mcp", "servers"] } else { &["mcp"] };
                add_to_json(&self.path, keys, json!({ "type": "local", "command": [bin] }))
            }
        }
    }
}

/// opencode 2 documents `mcp.servers` but still reads servers directly under `mcp`, the only layout
/// version 1 knows. So the old one is written unless the file already uses the new one.
fn opencode_nests(v: &Value) -> bool {
    v.pointer("/mcp/servers").is_some_and(|s| s.get("type").is_none())
}

fn read(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn read_json(path: &Path) -> Result<Value> {
    let s = read(path)?;
    if s.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&s).with_context(|| format!("{} is not plain JSON; add mailidx by hand", path.display()))
}

fn read_toml(path: &Path) -> Result<toml::Table> {
    read(path)?.parse().with_context(|| format!("{} is not valid TOML", path.display()))
}

fn add_to_json(path: &Path, keys: &[&str], entry: Value) -> Result<()> {
    let mut v = read_json(path)?;
    let mut at = &mut v;
    for key in keys {
        at = object(at, path)?.entry(*key).or_insert_with(|| json!({}));
    }
    object(at, path)?.insert("mail".into(), entry);
    replace(path, &(serde_json::to_string_pretty(&v)? + "\n"))
}

fn object<'a>(v: &'a mut Value, path: &Path) -> Result<&'a mut Map<String, Value>> {
    v.as_object_mut().ok_or_else(|| anyhow!("{} has an unexpected layout", path.display()))
}

/// Appended as text, because writing the parsed file back would drop its comments.
fn add_to_toml(path: &Path, bin: &str) -> Result<()> {
    let mut s = read(path)?;
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    if !s.is_empty() {
        s.push('\n');
    }
    s += &format!("[mcp_servers.mail]\ncommand = {}\n", toml::Value::from(bin));
    s.parse::<toml::Table>().with_context(|| format!("cannot add to {}; add mailidx by hand", path.display()))?;
    replace(path, &s)
}

/// The file belongs to another app and may hold other servers' keys: leave a copy, and never a half-written file.
fn replace(path: &Path, content: &str) -> Result<()> {
    // A link into a dotfiles folder stays a link.
    let path = &path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let new = path.with_file_name(format!("{name}.mailidx-new"));
    if path.exists() {
        std::fs::copy(path, path.with_file_name(format!("{name}.before-mailidx")))?;
        // Copied first, so the new file keeps the old one's permissions.
        std::fs::copy(path, &new)?;
    } else if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&new, content)?;
    std::fs::rename(&new, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mailidx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn client(path: PathBuf, format: Format) -> Client {
        Client { name: "test", app: false, path, format }
    }

    #[test]
    fn json_keeps_the_rest() {
        let dir = folder("json");
        let f = dir.join("mcp.json");
        let before = r#"{"theme":"dark","mcpServers":{"zeta":{"command":"z","env":{"KEY":"1"}},"alpha":{"command":"a"}}}"#;
        std::fs::write(&f, before).unwrap();
        let c = client(f.clone(), Format::Plain);
        assert!(!c.registered());
        c.register("/x/mailidx").unwrap();
        assert!(c.registered());
        let after = std::fs::read_to_string(&f).unwrap();
        let v: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(v["mcpServers"]["mail"]["command"], "/x/mailidx");
        assert_eq!(v["mcpServers"]["zeta"]["env"]["KEY"], "1");
        assert!(after.find("theme") < after.find("zeta") && after.find("zeta") < after.find("alpha"));
        assert_eq!(std::fs::read_to_string(dir.join("mcp.json.before-mailidx")).unwrap(), before);

        std::fs::write(&f, "{ // comment\n}").unwrap();
        assert!(c.register("/x/mailidx").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{ // comment\n}");
    }

    #[test]
    fn missing_folders_are_made_and_links_stay_links() {
        let dir = folder("links");
        let c = client(dir.join("a/b/mcp.json"), Format::Copilot);
        c.register("/x/mailidx").unwrap();
        assert!(c.registered());

        std::fs::write(dir.join("real.json"), "{}").unwrap();
        std::os::unix::fs::symlink(dir.join("real.json"), dir.join("link.json")).unwrap();
        client(dir.join("link.json"), Format::Plain).register("/x/mailidx").unwrap();
        assert!(dir.join("link.json").is_symlink());
        assert!(std::fs::read_to_string(dir.join("real.json")).unwrap().contains("/x/mailidx"));
    }

    #[test]
    fn toml_keeps_comments() {
        let dir = folder("toml");
        let f = dir.join("config.toml");
        std::fs::write(&f, "# mine\nmodel = \"x\"\n\n[mcp_servers.other]\ncommand = \"o\"").unwrap();
        let c = client(f.clone(), Format::Codex);
        assert!(!c.registered());
        c.register("/x/\"odd\"/mailidx").unwrap();
        assert!(c.registered());
        assert!(std::fs::read_to_string(&f).unwrap().starts_with("# mine\nmodel = \"x\"\n"));
        let t = read_toml(&f).unwrap();
        assert_eq!(t["mcp_servers"]["mail"]["command"].as_str(), Some("/x/\"odd\"/mailidx"));
        assert_eq!(t["mcp_servers"]["other"]["command"].as_str(), Some("o"));

        std::fs::write(&f, "mcp_servers = { other = { command = \"o\" } }\n").unwrap();
        assert!(c.register("/x/mailidx").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "mcp_servers = { other = { command = \"o\" } }\n");
    }

    #[test]
    fn opencode_keeps_the_layout_of_the_file() {
        assert!(!opencode_nests(&json!({})));
        assert!(!opencode_nests(&json!({"mcp": {"a": {"type": "local", "command": ["a"]}}})));
        assert!(!opencode_nests(&json!({"mcp": {"servers": {"type": "local", "command": ["a"]}}})));
        assert!(opencode_nests(&json!({"mcp": {"servers": {"a": {"type": "local", "command": ["a"]}}}})));
    }
}
