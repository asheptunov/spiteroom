//! Exercise the installed client's no-argument startup and live permission checks.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rpe_catalog::{
    open_apps::{Entry, OpenApp},
    Catalog,
};
use serde_json::{json, Value};

#[test]
fn server_follows_access_changes_over_stdio() {
    let home = tempfile::tempdir().unwrap();
    let catalog = home.path().join("Test photos.rpedb");
    drop(Catalog::open(&catalog).unwrap());
    let mut entry = Entry::new(&home.path().join(".spiteroom/open")).unwrap();
    let mut app = OpenApp {
        catalog,
        agents: false,
        used: 1,
    };
    entry.say(app.clone()).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_rpe-mcp"))
        .env(
            if cfg!(windows) { "USERPROFILE" } else { "HOME" },
            home.path(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in output.lines() {
            tx.send(serde_json::from_str::<Value>(&line.unwrap()).unwrap())
                .unwrap();
        }
    });
    let reply = |id| {
        let message = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], id);
        message["result"].clone()
    };
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}
    }});
    writeln!(input, "{init}").unwrap();
    let init_reply = reply(1);
    assert_eq!(
        init_reply["serverInfo"]["name"],
        rpe_core::brand::MCP_SERVER_NAME
    );
    assert_eq!(
        init_reply["serverInfo"]["title"],
        rpe_core::brand::DISPLAY_NAME
    );
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    for (id, allowed) in [(2, false), (3, true), (4, false)] {
        app.agents = allowed;
        entry.say(app.clone()).unwrap();
        let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"find_photos","arguments":{}}});
        writeln!(input, "{request}").unwrap();
        let result = reply(id);
        assert_eq!(result["isError"], !allowed, "{result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        if allowed {
            let found: Value = serde_json::from_str(text).unwrap();
            assert_eq!(found["catalog"], "Test photos");
            assert_eq!(found["found"], 0);
        } else {
            assert!(text.contains("turned off"), "{text}");
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    reader.join().unwrap();
    assert!(rx.try_recv().is_err());
}

#[test]
fn open_app_folder_uses_brand_dotdir() {
    let dir = rpe_catalog::open_apps::folder().expect("open apps folder");
    assert!(dir.ends_with(std::path::Path::new(rpe_core::brand::HOME_DOTDIR).join("open")));
}
