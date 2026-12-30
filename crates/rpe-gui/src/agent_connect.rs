//! Connect Spiteroom to an agent with one button.
//!
//! Each agent app has a command that adds a server to its own settings. Running
//! that command leaves the format of those settings to the app that owns them.
//! Spiteroom only reads them, to show whether it is connected.
use crate::v2;
use egui::{Context, Id, Ui};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NAME: &str = "spiteroom";
/// How long an agent app may take to change its settings.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long what the settings said is good for.
const FRESH: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Agent {
    Claude,
    ChatGpt,
    Antigravity,
}
const AGENTS: [Agent; 3] = [Agent::Claude, Agent::ChatGpt, Agent::Antigravity];

impl Agent {
    fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::ChatGpt => "ChatGPT",
            Agent::Antigravity => "Antigravity",
        }
    }
    /// The command to look for, and what installs it.
    fn program(self) -> (&'static str, &'static str) {
        match self {
            Agent::Claude => ("claude", "Claude Code"),
            Agent::ChatGpt => ("codex", "Codex"),
            Agent::Antigravity => ("agy", "Antigravity's command-line tool"),
        }
    }
    /// Where to get that command.
    fn download(self) -> &'static str {
        match self {
            Agent::Claude => "https://code.claude.com/docs/en/setup",
            Agent::ChatGpt => "https://developers.openai.com/codex/cli",
            Agent::Antigravity => "https://antigravity.google/docs/cli",
        }
    }
    fn remove(self) -> Vec<OsString> {
        let scope: &[&str] = match self {
            Agent::Claude => &["--scope", "user"],
            _ => &[],
        };
        let words = ["mcp", "remove"].iter().chain(scope).chain(&[NAME]);
        words.map(OsString::from).collect()
    }
    fn add(self, server: &Path) -> Vec<OsString> {
        let words: &[&str] = match self {
            Agent::Claude => &["mcp", "add", "--scope", "user", NAME, "--"],
            Agent::ChatGpt => &["mcp", "add", NAME, "--"],
            Agent::Antigravity => &["mcp", "add", NAME],
        };
        let words = words.iter().map(OsString::from);
        words.chain([server.into()]).collect()
    }
    /// Whether this agent's settings start exactly this server.
    fn connected(self, home: &Path, server: &Path) -> bool {
        let read = |file: &str| std::fs::read_to_string(home.join(file)).unwrap_or_default();
        let starts = match self {
            Agent::Claude => json_server(&read(".claude.json")),
            Agent::ChatGpt => toml_server(&read(".codex/config.toml")),
            Agent::Antigravity => json_server(&read(".gemini/config/mcp_config.json")),
        };
        starts.is_some_and(|command| Path::new(&command) == server)
    }
}

/// The command that starts Spiteroom's server, unless it names a catalog.
fn json_server(settings: &str) -> Option<String> {
    let settings: serde_json::Value = serde_json::from_str(settings).ok()?;
    let server = &settings["mcpServers"][NAME];
    let args = server["args"].as_array().map_or(0, Vec::len);
    let command = server["command"].as_str()?;
    (args == 0).then(|| command.to_string())
}

fn toml_server(settings: &str) -> Option<String> {
    let heading = format!("[mcp_servers.{NAME}]");
    let section = settings
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != heading)
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    let mut command = None;
    for line in section {
        match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("args", args)) if args != "[]" => return None,
            Some(("command", value)) => {
                let literal = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\''));
                command = match literal {
                    Some(text) => Some(text.to_string()),
                    // Escapes in the other kind of string are the same as JSON's.
                    None => serde_json::from_str(value).ok(),
                };
            }
            _ => {}
        }
    }
    command
}

struct Places {
    home: PathBuf,
    programs: Vec<PathBuf>,
    server: Option<PathBuf>,
}

impl Places {
    fn real() -> Option<Places> {
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = PathBuf::from(std::env::var_os(home).filter(|h| !h.is_empty())?);
        // An app opened from an icon may get a shorter PATH than a terminal.
        let mut programs: Vec<_> = [
            ".local/bin",
            ".claude/local",
            "AppData/Local/Programs/OpenAI/Codex/bin",
            "AppData/Local/agy/bin",
            "AppData/Roaming/npm",
        ]
        .iter()
        .map(|p| home.join(p))
        .collect();
        programs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        programs.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let server = std::env::current_exe().ok().and_then(|app| {
            let name = format!("rpe-mcp{}", std::env::consts::EXE_SUFFIX);
            Some(app.parent()?.join(name)).filter(|p| p.is_file())
        });
        Some(Places {
            home,
            programs,
            server,
        })
    }
    fn program(&self, agent: Agent) -> Option<PathBuf> {
        let endings: &[&str] = if cfg!(windows) {
            &["exe", "cmd"]
        } else {
            &[""]
        };
        let name = Path::new(agent.program().0);
        let folders = self.programs.iter().filter(|p| p.is_absolute());
        let mut files =
            folders.flat_map(|p| endings.iter().map(|e| p.join(name).with_extension(e)));
        files.find(|p| p.is_file())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Missing,
    Off,
    On,
}

struct Connections {
    places: Places,
    states: [State; 3],
    read: Option<Instant>,
    busy: bool,
    /// How the last change went, when there is more to say than its row shows.
    said: Option<Result<String, String>>,
}
type Shared = Arc<Mutex<Connections>>;

fn key() -> Id {
    Id::new("agent connections")
}

pub(crate) fn start(ctx: &Context) {
    if let Some(places) = Places::real() {
        install(ctx, places);
    }
}

fn install(ctx: &Context, places: Places) {
    let connections = Connections {
        places,
        states: [State::Missing; 3],
        read: None,
        busy: false,
        said: None,
    };
    let shared: Shared = Arc::new(Mutex::new(connections));
    ctx.data_mut(|d| d.insert_temp(key(), shared));
}

impl Connections {
    fn refresh(&mut self) {
        if self.busy || self.read.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        let server = self.places.server.as_deref().unwrap_or(Path::new(""));
        self.states = AGENTS.map(|agent| match self.places.program(agent) {
            None => State::Missing,
            Some(_) if agent.connected(&self.places.home, server) => State::On,
            Some(_) => State::Off,
        });
        self.read = Some(Instant::now());
    }
}

/// A row for each agent. Returns whether the user connected one, which also
/// lets it work here.
pub(super) fn rows(ui: &mut Ui) -> bool {
    let shared = ui.data(|d| d.get_temp::<Shared>(key()));
    let Some(mut now) = shared.as_ref().and_then(|s| s.lock().ok()) else {
        ui.weak("This copy of Spiteroom can't connect to agents.");
        return false;
    };
    let Some(server) = now.places.server.clone() else {
        ui.weak("This copy of Spiteroom came without its agent connection. Install Spiteroom again to add it.");
        return false;
    };
    now.refresh();
    let mut chosen = None;
    for (agent, state) in AGENTS.into_iter().zip(now.states) {
        row(ui, agent.name(), |ui| match state {
            State::Missing => {
                let product = agent.program().1;
                let button = ui.button(format!("Get {product}"));
                let why = format!("Open the {product} download page in your browser.");
                if v2::help(button, &why).clicked() {
                    if let Err(e) = crate::platform::open_url(agent.download()) {
                        now.said = Some(Err(e));
                    }
                }
                ui.weak("Not installed");
            }
            State::Off => {
                let button = egui::Button::new("Connect");
                let button = ui.add_enabled(!now.busy, button);
                name(&button, &format!("Connect {}", agent.name()));
                if button.clicked() {
                    chosen = Some((agent, true));
                }
            }
            State::On => {
                if disconnect(ui, agent, !now.busy) {
                    chosen = Some((agent, false));
                }
                connected(ui);
            }
        });
    }
    setup(ui, &server);
    if now.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            v2::note(ui, "Updating your agent's settings…");
        });
    }
    match &now.said {
        Some(Ok(message)) => drop(v2::note(ui, message)),
        Some(Err(e)) => drop(ui.colored_label(ui.visuals().error_fg_color, e)),
        None => {}
    }
    let Some((agent, on)) = chosen else {
        return false;
    };
    now.busy = true;
    now.said = None;
    let program = now.places.program(agent);
    let home = now.places.home.clone();
    drop(now);
    let (ctx, shared) = (ui.ctx().clone(), shared.clone());
    std::thread::spawn(move || {
        let said = change(agent, on, program.as_deref(), &home, &server);
        if let Some(Ok(mut now)) = shared.as_ref().map(|s| s.lock()) {
            now.busy = false;
            now.read = None;
            now.said = said.transpose();
        }
        ctx.request_repaint();
    });
    on
}

fn row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(label);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, value);
    });
}

/// Red, because it ends something that works.
fn disconnect(ui: &mut Ui, agent: Agent, enabled: bool) -> bool {
    let red = ui.visuals().error_fg_color;
    let id = Id::new("disconnect agent").with(agent.name());
    let mut button = egui::Button::new(egui::RichText::new("Disconnect").color(red));
    // A fixed outline would hide the one that shows keyboard focus.
    if ui.data(|d| d.get_temp(id)) != Some(true) {
        button = button.stroke((1., red));
    }
    let button = ui.add_enabled(enabled, button);
    ui.data_mut(|d| d.insert_temp(id, button.has_focus()));
    name(&button, &format!("Disconnect {}", agent.name()));
    button.clicked()
}

fn connected(ui: &mut Ui) {
    let green = crate::update_notice::accent(ui.visuals());
    ui.colored_label(green, "Connected");
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16., 16.), egui::Sense::hover());
    let points = [(-6., 0.), (-2., 4.), (6., -5.)].map(|(x, y)| rect.center() + egui::vec2(x, y));
    let stroke = egui::epaint::PathStroke::new(2., green);
    ui.painter().add(egui::Shape::line(points.into(), stroke));
}

/// The settings for any other agent, shown so people see what they copy.
fn setup(ui: &mut Ui, server: &Path) {
    let text = format!(
        "{:#}",
        serde_json::json!({"mcpServers": {NAME: {"command": server}}})
    );
    ui.label("Another agent");
    v2::note(ui, "Add this to the agent's MCP settings.");
    let copied = Id::new("agent setup copied");
    egui::Frame::group(ui.style())
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(v2::rounding(ui.ctx(), 10))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let now = ui.input(|i| i.time);
                let at: Option<f64> = ui.data(|d| d.get_temp(copied));
                let recent = at.is_some_and(|at| now - at < 2.);
                let (label, glyph) = if recent {
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                    ("Copied", "check")
                } else {
                    ("Copy setup", "copy")
                };
                if v2::icon(ui, label, glyph).clicked() {
                    ui.ctx().copy_text(text.clone());
                    ui.data_mut(|d| d.insert_temp(copied, now));
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let code = egui::RichText::new(&text).monospace();
                    ui.add(egui::Label::new(code).wrap().selectable(true));
                });
            });
        });
}

/// Three buttons with the same word need different names for a screen reader.
fn name(button: &egui::Response, label: &str) {
    let enabled = button.enabled();
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
}

fn change(
    agent: Agent,
    on: bool,
    program: Option<&Path>,
    home: &Path,
    server: &Path,
) -> Result<Option<String>, String> {
    let (_, product) = agent.program();
    let program = program.ok_or_else(|| format!("{product} is no longer installed."))?;
    let removed = run(program, &agent.remove());
    let done = if on {
        // Removing fails when there was nothing to replace.
        run(program, &agent.add(server))
    } else {
        removed
    };
    let who = agent.name();
    let failed = if on { "connect to" } else { "disconnect from" };
    done.map_err(|e| format!("Couldn't {failed} {who}. {e}"))?;
    if agent.connected(home, server) != on {
        return Err(format!(
            "Couldn't {failed} {who}. Its settings didn't change."
        ));
    }
    Ok(on.then(|| format!("Start a new session in {who} and ask about your photos.")))
}

fn run(program: &Path, args: &[OsString]) -> Result<(), String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let started = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if started.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            return Err("It took too long to answer.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said.lines().last().unwrap_or("It gave no reason.").into())
}

#[cfg(test)]
#[path = "agent_connect_tests.rs"]
mod tests;
