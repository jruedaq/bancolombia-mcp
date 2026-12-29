//! Runs the real `bcol` binary against a fake bank. All data is made up.

use std::{
    env, fs,
    io::{BufRead as _, BufReader, Write as _},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use assert_cmd::{assert::OutputAssertExt as _, cargo::cargo_bin};
use bancolombia_mcp::{
    bank::{ACCOUNTS_PATH, TRANSACTIONS_PATH},
    extension,
    paths::Paths,
    session::{Session, SessionStore},
};
use predicates::{prelude::*, str::contains};
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, header, method, path},
};

const TOKEN: &str = "Bearer fake-token";
const COOKIES: &str = "sid=fake-cookie";
const SAVINGS: &str = "10000001234";
const CHECKING: &str = "20000005678";

/// A computer with its own home directory, connected to a fake bank.
struct Computer {
    home: TempDir,
    bank: MockServer,
}

impl Computer {
    async fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
            bank: MockServer::start().await,
        }
    }

    /// One with a saved session and a bank that answers everything.
    async fn ready() -> Self {
        let computer = Self::new().await;
        computer.save_session();
        computer.serve_accounts().await;
        computer.serve_transactions().await;
        computer
    }

    fn bcol(&self, args: &[&str]) -> Command {
        let mut command = Command::new(cargo_bin!("bcol"));
        command
            .args(args)
            .env("BCOL_TEST_HOME", self.home.path())
            .env("BCOL_TEST_API_URL", self.bank.uri())
            .env("BCOL_LOG", "trace");
        command
    }

    fn store(&self) -> SessionStore {
        SessionStore::open(&Paths::under(self.home.path()))
    }

    fn save_session(&self) {
        let headers = [("authorization".to_owned(), TOKEN.to_owned())];
        let session = Session::new(headers, COOKIES.to_owned());
        self.store().save(&session).unwrap();
    }

    async fn serve_accounts(&self) {
        let accounts = json!({"data": {"accounts": [
            {
                "type": "CUENTA_DE_AHORRO",
                "number": SAVINGS,
                "name": "Ahorros de prueba",
                "currency": "COP",
                "balances": {"available": 1_234_567.89},
            },
            {
                "type": "CUENTA_CORRIENTE",
                "number": CHECKING,
                "name": "Corriente de prueba",
                "currency": "COP",
                "balances": {"available": 50_000},
            },
        ]}});
        Mock::given(method("GET"))
            .and(path(ACCOUNTS_PATH))
            .and(header("authorization", TOKEN))
            .and(header("cookie", COOKIES))
            .respond_with(ResponseTemplate::new(200).set_body_json(accounts))
            .mount(&self.bank)
            .await;
    }

    async fn serve_transactions(&self) {
        let pages = [
            json!([
                {
                    "transactionDate": "2026/01/31",
                    "description": "PAGO DE NOMINA",
                    "amount": 3_000_000,
                    "type": "DEBITO",
                    "reference1": "REF-1",
                },
                {
                    "transactionDate": "2026/01/15",
                    "description": "COMPRA EN CAFE",
                    "amount": -12_500.5,
                    "type": "CREDITO",
                },
            ]),
            json!([{
                "transactionDate": "2026/01/01",
                "description": "RETIRO EN CAJERO",
                "amount": -200_000,
                "type": "CREDITO",
            }]),
            json!([]),
        ];
        for (key, transactions) in (1..).zip(pages) {
            let page = json!({"data": {"transactions": transactions}});
            Mock::given(method("POST"))
                .and(path(TRANSACTIONS_PATH))
                .and(body_partial_json(json!({"pagination": {"key": key}})))
                .respond_with(ResponseTemplate::new(200).set_body_json(page))
                .mount(&self.bank)
                .await;
        }
    }
}

/// Plays the part of the browser when the extension delivers a session.
fn deliver_session(computer: &Computer) -> Value {
    let message = json!({"headers": [
        {"name": "Authorization", "value": TOKEN},
        {"name": "Cookie", "value": COOKIES},
        {"name": "User-Agent", "value": "Mozilla/5.0"},
    ]})
    .to_string();
    let mut host = computer
        .bcol(&[&extension::origin()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = host.stdin.take().unwrap();
    let length = u32::try_from(message.len()).unwrap();
    input.write_all(&length.to_ne_bytes()).unwrap();
    input.write_all(message.as_bytes()).unwrap();
    let output = host.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout[4..]).unwrap()
}

fn assert_no_secrets(output: &Output) {
    let shown = [&output.stdout[..], &output.stderr[..]].concat();
    let shown = String::from_utf8(shown).unwrap();
    assert!(!shown.contains("fake-"), "{shown}");
}

#[cfg_attr(windows, ignore = "writes to the real registry")]
#[tokio::test]
async fn logs_in_through_the_browser_extension() {
    let computer = Computer::new().await;
    computer.serve_accounts().await;
    computer
        .bcol(&["login", "--no-open"])
        .assert()
        .code(1)
        .stderr(contains("bcol extension install"));

    computer
        .bcol(&["extension", "install", "--browser", "edge", "--no-open"])
        .assert()
        .success()
        .stdout(contains("edge://extensions").and(contains("clipboard").not()));
    assert_eq!(deliver_session(&computer), json!({"status": "ignored"}));

    let login = computer
        .bcol(&["login", "--no-open"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !computer.store().is_expecting_login().unwrap() {
        assert!(Instant::now() < deadline, "bcol never asked for a session");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(deliver_session(&computer), json!({"status": "saved"}));

    let output = login.wait_with_output().unwrap();
    assert_no_secrets(&output);
    output
        .assert()
        .success()
        .stdout(contains("Microsoft Edge").and(contains("bcol transactions 1234")));
    assert_eq!(deliver_session(&computer), json!({"status": "ignored"}));
    computer.bcol(&["status"]).assert().success();

    computer.bcol(&["logout"]).assert().success();
    computer.bcol(&["status"]).assert().code(3);
    computer
        .bcol(&["extension", "remove"])
        .assert()
        .success()
        .stdout(contains("edge://extensions"));
}

/// Uses stand-ins for the programs of the desktop, to leave the real one alone.
#[cfg(unix)]
#[tokio::test]
async fn copies_the_path_of_the_extension() {
    use std::os::unix::fs::PermissionsExt as _;

    let computer = Computer::new().await;
    let programs = computer.home.path().join("programs");
    fs::create_dir(&programs).unwrap();
    for (name, script) in [
        ("open", "exit"),
        ("xdg-open", "exit"),
        ("pbcopy", "cat > \"$BCOL_TEST_HOME/copied\""),
        ("wl-copy", "cat > \"$BCOL_TEST_HOME/copied\""),
    ] {
        let program = programs.join(name);
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = env::var_os("PATH").unwrap();
    let path = env::join_paths([programs].into_iter().chain(env::split_paths(&path))).unwrap();

    computer
        .bcol(&["extension", "install", "--browser", "edge"])
        .env("PATH", path)
        .assert()
        .success()
        .stdout(contains("its path is on your clipboard"));

    let copied = fs::read_to_string(computer.home.path().join("copied")).unwrap();
    let extension = Paths::under(computer.home.path()).extension_dir();
    assert_eq!(copied, extension.to_str().unwrap());
}

#[tokio::test]
async fn lists_accounts_in_every_format() {
    let computer = Computer::ready().await;

    computer
        .bcol(&["accounts"])
        .assert()
        .success()
        .stdout(contains(SAVINGS).and(contains("$1.234.567,89")));
    computer
        .bcol(&["accounts", "--format", "csv"])
        .assert()
        .success()
        .stdout(
            "number,name,kind,currency,available\n\
             10000001234,Ahorros de prueba,savings,COP,1234567.89\n\
             20000005678,Corriente de prueba,checking,COP,50000\n",
        );
    let output = computer
        .bcol(&["balance", "--format", "json"])
        .output()
        .unwrap();
    assert_no_secrets(&output);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([
            {
                "account": "1234",
                "name": "Ahorros de prueba",
                "kind": "savings",
                "currency": "COP",
                "available": 1_234_567.89,
            },
            {
                "account": "5678",
                "name": "Corriente de prueba",
                "kind": "checking",
                "currency": "COP",
                "available": 50_000,
            },
        ])
    );
}

#[tokio::test]
async fn lists_every_page_of_movements() {
    let computer = Computer::ready().await;
    let range = ["--from", "2026-01-01", "--to", "2026-01-31"];

    computer
        .bcol(&[&["transactions", "1234", "--format", "csv"], &range[..]].concat())
        .assert()
        .success()
        .stdout(
            "date,description,amount,reference\n\
             2026-01-31,PAGO DE NOMINA,3000000,REF-1\n\
             2026-01-15,COMPRA EN CAFE,-12500.5,\n\
             2026-01-01,RETIRO EN CAJERO,-200000,\n",
        );
    computer
        .bcol(&[&["transactions", "1234"], &range[..]].concat())
        .assert()
        .success()
        .stdout(contains("Net $2.787.499,50").and(contains('\u{1b}').not()));
}

#[tokio::test]
async fn failures_have_their_own_exit_code() {
    let computer = Computer::new().await;
    for wrong in [&["12"][..], &["1234", "--from", "2999-01-01"]] {
        computer
            .bcol(&[&["transactions"], wrong].concat())
            .assert()
            .code(2);
    }
    computer
        .bcol(&["accounts"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(contains("bcol login"));

    computer.save_session();
    computer.bcol(&["accounts"]).assert().code(1);

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&computer.bank)
        .await;
    computer
        .bcol(&["accounts"])
        .assert()
        .code(3)
        .stderr(contains("expired"));
    assert!(computer.store().load().unwrap().is_none());
}

/// An assistant connected to `bcol mcp`.
struct Assistant {
    server: Child,
    replies: BufReader<std::process::ChildStdout>,
    last_id: u32,
}

impl Assistant {
    fn connect(computer: &Computer) -> Self {
        let mut server = computer
            .bcol(&["mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let replies = BufReader::new(server.stdout.take().unwrap());
        let mut assistant = Self {
            server,
            replies,
            last_id: 0,
        };
        assistant.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"},
            }),
        );
        assistant.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        assistant
    }

    fn send(&mut self, message: Value) {
        writeln!(self.server.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.last_id += 1;
        let id = self.last_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.replies.read_line(&mut line).unwrap();
        let mut reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply["result"].take()
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
    }

    /// Closes the connection, which must also stop the server.
    fn disconnect(mut self) {
        drop(self.server.stdin.take());
        assert!(self.server.wait().unwrap().success());
    }
}

#[tokio::test]
async fn serves_read_only_tools_over_mcp() {
    let computer = Computer::ready().await;
    let mut assistant = Assistant::connect(&computer);

    let tools = assistant.request("tools/list", json!({}));
    let tools = tools["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["get_accounts", "get_transactions", "session_status"]
    );
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );

    let accounts = assistant.call("get_accounts", json!({}));
    assert!(!accounts.to_string().contains(SAVINGS));
    let first = &accounts["structuredContent"]["accounts"][0];
    assert_eq!(first["account"], "1234");
    assert_eq!(first["available"], json!(1_234_567.89));

    let statement = assistant.call(
        "get_transactions",
        json!({"account": "1234", "from": "2026-01-01", "to": "2026-01-31"}),
    );
    let statement = &statement["structuredContent"];
    assert_eq!(statement["transactions"].as_array().unwrap().len(), 3);
    assert_eq!(statement["money_out"], json!(212_500.5));
    assert_eq!(statement["net"], json!(2_787_499.5));

    let status = assistant.call("session_status", json!({}));
    assert_eq!(status["structuredContent"]["status"], "active");
    assistant.disconnect();
}

#[tokio::test]
async fn mcp_tells_the_assistant_how_to_recover() {
    let computer = Computer::new().await;
    let mut assistant = Assistant::connect(&computer);

    let status = assistant.call("session_status", json!({}));
    assert_eq!(status["structuredContent"]["status"], "none");

    let accounts = assistant.call("get_accounts", json!({}));
    assert_eq!(accounts["isError"], true);
    let text = accounts["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("bcol login"), "{text}");

    let bad_date = json!({"account": "1234", "from": "yesterday"});
    let transactions = assistant.call("get_transactions", bad_date);
    assert_eq!(transactions["isError"], true);
    assistant.disconnect();
}
