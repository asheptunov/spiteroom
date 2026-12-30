use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

#[test]
fn each_agent_gets_its_own_commands() {
    let words = |args: Vec<OsString>| {
        let args = args.into_iter().map(|a| a.into_string().unwrap());
        args.collect::<Vec<_>>().join(" ")
    };
    let server = Path::new("/apps/rpe-mcp");
    let add = AGENTS.map(|a| words(a.add(server)));
    assert_eq!(
        add,
        [
            "mcp add --scope user spiteroom -- /apps/rpe-mcp",
            "mcp add spiteroom -- /apps/rpe-mcp",
            "mcp add spiteroom /apps/rpe-mcp",
        ]
    );
    let remove = AGENTS.map(|a| words(a.remove()));
    assert_eq!(remove[0], "mcp remove --scope user spiteroom");
    assert_eq!(remove[1], "mcp remove spiteroom");
}

#[test]
fn a_connection_counts_only_if_it_starts_this_copy_without_a_catalog() {
    let home = tempfile::tempdir().unwrap();
    let server = Path::new(r"C:\Apps\rpe-mcp.exe");
    let write = |file: &str, text: &str| {
        let file = home.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let on = || AGENTS.map(|a| a.connected(home.path(), server));
    assert_eq!(on(), [false; 3]);
    let json = |args: &str| {
        format!(
            r#"{{"mcpServers": {{"spiteroom": {{"command": "C:\\Apps\\rpe-mcp.exe"{args}}}}}}}"#
        )
    };
    write(".claude.json", &json(r#", "args": []"#));
    write(".gemini/config/mcp_config.json", &json(""));
    write(
        ".codex/config.toml",
        "model = \"x\"\n[mcp_servers.other]\ncommand = 'a'\n\n[mcp_servers.spiteroom]\ncommand = 'C:\\Apps\\rpe-mcp.exe'\n\n[tui]\nargs = [1]\n",
    );
    assert_eq!(on(), [true; 3]);
    write(".claude.json", &json(r#", "args": ["old.rpedb"]"#));
    write(".gemini/config/mcp_config.json", "not json");
    write(
        ".codex/config.toml",
        "[mcp_servers.spiteroom]\ncommand = \"C:\\\\Other\\\\rpe-mcp.exe\"\n",
    );
    assert_eq!(on(), [false; 3]);
}

/// A stand-in for Claude's command that edits the settings it is told to.
fn fake_claude(home: &Path) -> PathBuf {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let settings = home.join(".claude.json");
    let settings = settings.display();
    let server = home.join("rpe-mcp").display().to_string();
    let entry = serde_json::json!({"mcpServers": {NAME: {"command": server, "args": []}}});
    std::fs::write(home.join("added.json"), entry.to_string()).unwrap();
    let added = home.join("added.json");
    let added = added.display();
    if cfg!(windows) {
        let script = format!(
            "@if \"%2\"==\"add\" (copy /y \"{added}\" \"{settings}\" >nul) else (del \"{settings}\" 2>nul)\r\n"
        );
        std::fs::write(bin.join("claude.cmd"), script).unwrap();
    } else {
        let script = format!(
            "#!/bin/sh\nif [ \"$2\" = add ]; then cp '{added}' '{settings}'; else rm -f '{settings}'; fi\n"
        );
        let file = bin.join("claude");
        std::fs::write(&file, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    bin
}

#[test]
fn one_click_connects_and_another_disconnects() {
    let home = tempfile::tempdir().unwrap();
    let bin = fake_claude(home.path());
    let server = home.path().join("rpe-mcp");
    let mut h = Harness::new_ui_state(|ui, on: &mut bool| *on |= rows(ui), false);
    h.run_steps(2);
    h.get_by_label_contains("can't connect to agents");
    install(
        &h.ctx,
        Places {
            home: home.path().into(),
            programs: vec![bin],
            server: Some(server.clone()),
        },
    );
    h.run_steps(2);
    assert_eq!(h.query_all_by_label("Not installed").count(), 2);
    for (agent, shown) in [("Claude", true), ("ChatGPT", false), ("Antigravity", false)] {
        let label = format!("Connect {agent}");
        let connect = h.query_by_label(&label);
        assert_eq!(connect.is_some(), shown, "{agent}");
    }
    h.get_by_label("Get Codex");
    h.get_by_label("Get Antigravity's command-line tool");
    for (press, then) in [
        (
            "Connect Claude",
            "Start a new session in Claude and ask about your photos.",
        ),
        ("Disconnect Claude", "Connect Claude"),
    ] {
        h.get_by_label(press).click();
        let limit = Instant::now() + Duration::from_secs(30);
        while h.query_by_label(then).is_none() {
            assert!(Instant::now() < limit, "{press}");
            std::thread::sleep(Duration::from_millis(20));
            h.run_steps(1);
        }
        let on = Agent::Claude.connected(home.path(), &server);
        assert_eq!(on, press == "Connect Claude");
        if on {
            let left = |label: &str| h.get_by_label(label).rect().left();
            let gap = left("Connected") - h.get_by_label("Claude").rect().right();
            assert!((0. ..50.).contains(&gap), "beside the name: {gap}");
            assert!(left("Connected") < left("Disconnect Claude"));
        }
    }
    assert!(*h.state(), "connecting lets the agent work here");
}

#[test]
fn a_failure_says_which_agent_and_why() {
    let home = tempfile::tempdir().unwrap();
    let server = home.path().join("rpe-mcp");
    let error = change(Agent::ChatGpt, true, None, home.path(), &server).unwrap_err();
    assert_eq!(error, "Codex is no longer installed.");
    let gone = home.path().join("codex");
    let error = change(Agent::ChatGpt, true, Some(&gone), home.path(), &server).unwrap_err();
    assert!(error.starts_with("Couldn't connect to ChatGPT."), "{error}");
}

#[test]
fn another_agent_sees_what_it_copies() {
    for new in crate::a11y_harness::UIS {
        let home = tempfile::tempdir().unwrap();
        let mut h = Harness::new_ui(|ui| _ = rows(ui));
        v2::enable(&h.ctx, new);
        let places = Places {
            home: home.path().into(),
            programs: Vec::new(),
            server: Some(home.path().join("rpe-mcp")),
        };
        install(&h.ctx, places);
        h.run_steps(2);
        assert_eq!(h.query_all_by_label("Not installed").count(), 3);
        let shown = h.get_by_label_contains("mcpServers");
        let shown = shown
            .accesskit_node()
            .label()
            .or(shown.accesskit_node().value());
        h.get_by_label("Copy setup").click();
        h.step();
        let copied = h
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
        assert_eq!(copied, shown);
        assert!(copied.is_some());
        h.run_steps(1);
        h.get_by_label("Copied");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn finder_launch_keeps_system_tools_and_finds_node() {
    let path = launcher_path(
        Path::new("/Users/test/.local/bin/codex"),
        std::ffi::OsStr::new("/usr/bin:/bin"),
    )
    .unwrap();
    let dirs: Vec<_> = std::env::split_paths(&path).collect();
    assert_eq!(
        dirs,
        [
            "/usr/bin",
            "/bin",
            "/Users/test/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin"
        ]
        .map(PathBuf::from)
    );
}
