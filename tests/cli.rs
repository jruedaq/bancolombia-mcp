//! Runs the real `bcol` binary with a fake browser and bank. All data is made up.

use std::{
    env, fs,
    io::{BufRead as _, BufReader, Write as _},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use assert_cmd::{assert::OutputAssertExt as _, cargo::cargo_bin};
use bancolombia_mcp::{
    credentials::{Credentials, Keychain},
    extension,
    native_host::{PROTOCOL, read_message, write_message},
    paths::Paths,
    session::SessionStore,
};
use predicates::{prelude::*, str::contains};
use serde_json::{Value, json};
use tempfile::TempDir;

const SAVINGS: &str = "10000001234";
const CHECKING: &str = "20000005678";
const PHONE: &str = "9990004321";

type Response = (u16, Value);

/// A computer with its own home directory.
struct Computer {
    home: TempDir,
}

impl Computer {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn bcol(&self, args: &[&str]) -> Command {
        let mut command = Command::new(cargo_bin!("bcol"));
        command
            .args(args)
            .env("BCOL_TEST_HOME", self.home.path())
            .env("BCOL_LOG", "trace");
        command
    }

    fn store(&self) -> SessionStore {
        SessionStore::open(&Paths::under(self.home.path()))
    }

    /// Not the real one.
    fn keychain(&self) -> Keychain {
        Keychain::open(&Paths::for_tests(self.home.path()))
    }

    /// Opens a browser where the customer has just logged in to `bank`.
    fn browser(&self, bank: fn(&Value) -> Response) -> Browser {
        let _login = self
            .store()
            .expect_login(Duration::from_secs(60), false)
            .unwrap();
        let (browser, answer) = Browser::open(self, &json!({"protocol": PROTOCOL}), bank);
        assert_eq!(answer, json!({"status": "connected"}));
        browser
    }

    /// Runs `bcol login` until it waits for the browser.
    fn start_login(&self) -> Child {
        let login = self
            .bcol(&["login", "--no-open"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.store().is_expecting_login().unwrap() {
            assert!(Instant::now() < deadline, "bcol never waited for a login");
            thread::sleep(Duration::from_millis(20));
        }
        login
    }
}

/// A browser whose extension has started `bcol`. It closes when dropped.
struct Browser {
    host: Child,
}

impl Browser {
    /// Returns what `bcol` answered to the first message of the extension.
    fn open(computer: &Computer, hello: &Value, bank: fn(&Value) -> Response) -> (Self, Value) {
        let mut host = computer
            .bcol(&[&extension::origin()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = host.stdin.take().unwrap();
        let mut output = host.stdout.take().unwrap();
        write_message(&mut input, hello).unwrap();
        let answer = read_message(&mut output).unwrap();
        thread::spawn(move || {
            // Dropping `input` at the end also stops `bcol`.
            while let Ok(question) = read_message::<Value>(&mut output) {
                if question["status"] == "closed" {
                    return;
                }
                let (status, body) = bank(&question);
                let body = body.to_string();
                let answer = json!({"id": question["id"], "status": status, "body": body});
                write_message(&mut input, &answer).unwrap();
            }
        });
        (Self { host }, answer)
    }

    /// Whether `bcol` ends by itself.
    fn is_dismissed(&mut self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.host.try_wait().unwrap() {
                return status.success();
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.host.kill();
        let _ = self.host.wait();
    }
}

fn bank(question: &Value) -> Response {
    let data = match question["query"].as_str() {
        Some("accounts") => accounts(),
        Some("cards") => json!({"cards": [{
            "customName": null,
            "description": "VISA DE PRUEBA",
            "customerCard": {
                "number": {"enc": "fake+secret==", "masked": "************4321"},
                "balance": [
                    {"description": "SALDO_DISPONIBLE", "currency": "COP", "amount": 3_000_000},
                    {"description": "DEUDA_A_LA_FECHA", "currency": "COP", "amount": 250_000.5},
                    {"description": "DEUDA_A_LA_FECHA", "currency": "USD", "amount": 12.5},
                ],
            },
        }]}),
        _ => transactions(question),
    };
    (200, json!({"data": data}))
}

fn accounts() -> Value {
    json!({
        "accounts": [
            {
                "type": "CUENTA_DE_AHORRO",
                "number": SAVINGS,
                "name": "TITULAR DE PRUEBA",
                "customName": "Viajes",
                "currency": "COP",
                "balances": {"available": 1_234_567.89},
            },
            {
                "type": "CUENTA_CORRIENTE",
                "number": CHECKING,
                "name": "TITULAR DE PRUEBA",
                "customName": null,
                "currency": "COP",
                "balances": {"available": 50_000},
            },
        ],
        "products": [{"products": [
            {"type": "TARJETA", "description": "Personal Visa"},
            {"type": "OTRO", "description": "Producto nuevo"},
        ]}],
    })
}

fn transactions(question: &Value) -> Value {
    let movement = |date: &str, description: &str, amount: f64| {
        let kind = if amount < 0.0 { "CREDITO" } else { "DEBITO" };
        json!({
            "transactionDate": date,
            "description": description,
            "amount": amount,
            "type": kind,
            "reference1": null,
        })
    };
    let transactions = match question["page"].as_u64().unwrap() {
        1 => json!([
            {
                "transactionDate": "2026/01/31",
                "description": "PAGO DE NOMINA",
                "amount": 3_000_000,
                "type": "DEBITO",
                "reference1": PHONE,
            },
            movement("2026/01/15", "COMPRA EN CAFE", -12_500.5),
            movement("2026/01/14", "COMPRA EN LIBRERIA", -40_000.0),
            movement("2026/01/10", "PAGO DE SERVICIOS", -85_000.0),
            movement("2026/01/02", "ABONO INTERESES", 150.5),
        ]),
        _ => json!([movement("2026/01/01", "RETIRO EN CAJERO", -200_000.0)]),
    };
    json!({"transactions": transactions})
}

#[cfg_attr(windows, ignore = "writes to the real registry")]
#[test]
fn logs_in_through_the_browser_extension() {
    let computer = Computer::new();
    let hello = json!({"protocol": PROTOCOL});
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
    let (_, answer) = Browser::open(&computer, &hello, bank);
    assert_eq!(answer, json!({"status": "ignored"}));

    let login = computer.start_login();
    let (mut browser, answer) = Browser::open(&computer, &hello, bank);
    assert_eq!(answer, json!({"status": "connected"}));
    let output = login.wait_with_output().unwrap();
    let session = computer.store().load().unwrap().unwrap();
    let shown = String::from_utf8([&output.stdout[..], &output.stderr].concat()).unwrap();
    for secret in [session.greeting(), session.password(), SAVINGS] {
        assert!(!shown.contains(secret), "{shown}");
    }
    output
        .assert()
        .success()
        .stdout(contains("Microsoft Edge").and(contains("bcol transactions 1234")));
    computer.bcol(&["status"]).assert().success();

    // A new login replaces the previous one.
    let login = computer.start_login();
    assert!(browser.is_dismissed());
    let (mut browser, _) = Browser::open(&computer, &hello, bank);
    login.wait_with_output().unwrap().assert().success();

    computer.bcol(&["logout"]).assert().success();
    assert!(browser.is_dismissed());
    computer.bcol(&["status"]).assert().code(3);
    computer
        .bcol(&["extension", "remove"])
        .assert()
        .success()
        .stdout(contains("edge://extensions"));
}

#[cfg_attr(windows, ignore = "writes to the real registry")]
#[test]
fn asks_to_reload_an_outdated_extension() {
    let computer = Computer::new();
    computer
        .bcol(&["extension", "install", "--browser", "edge", "--no-open"])
        .assert()
        .success();
    let login = computer.start_login();

    // The first version of the extension sent the headers of the bank's page.
    let (mut browser, answer) = Browser::open(&computer, &json!({"headers": []}), bank);

    assert_eq!(answer["status"], "error");
    assert!(browser.is_dismissed());
    login
        .wait_with_output()
        .unwrap()
        .assert()
        .code(1)
        .stderr(contains("reload it in edge://extensions"));

    // After updating `bcol`, there is no point in opening the bank's website.
    let script = Paths::under(computer.home.path())
        .extension_dir()
        .join("background.js");
    fs::write(script, "outdated").unwrap();
    computer
        .bcol(&["login", "--no-open"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("reload it in edge://extensions"));
}

#[cfg_attr(windows, ignore = "writes to the real registry")]
#[test]
fn logs_in_with_the_saved_password() {
    let computer = Computer::new();
    computer
        .bcol(&["extension", "install", "--browser", "edge", "--no-open"])
        .assert()
        .success();
    let credentials = Credentials::new("fake-user", "fake-password");
    computer.keychain().save(&credentials).unwrap();
    let page = json!({"protocol": PROTOCOL, "purpose": "login"});
    let login = |expected: Value| {
        let login = computer.start_login();
        let (_, answer) = Browser::open(&computer, &page, bank);
        assert_eq!(answer, expected);
        login
    };
    let finish = |login: Child, expected: &str| {
        let (_browser, _) = Browser::open(&computer, &json!({"protocol": PROTOCOL}), bank);
        let output = login.wait_with_output().unwrap();
        let shown = String::from_utf8([&output.stdout[..], &output.stderr].concat()).unwrap();
        assert!(!shown.contains("fake-"), "{shown}");
        output.assert().success().stdout(contains(expected));
    };
    let approved = json!({
        "status": "approved",
        "username": "fake-user",
        "password": "fake-password",
    });

    finish(login(approved.clone()), "Approve with Touch ID");

    // This time, the bank rejects it.
    let mut failed = login(approved);
    failed.kill().unwrap();
    failed.wait().unwrap();
    finish(
        login(json!({"status": "ignored"})),
        "bcol will not use it again",
    );
    assert!(!computer.store().is_password_in_doubt());

    computer
        .bcol(&["logout", "--forget-password"])
        .assert()
        .success()
        .stdout(contains("Deleted your username and password"));
    assert!(!computer.keychain().has_credentials().unwrap());
}

#[test]
fn the_session_ends_with_the_browser() {
    let computer = Computer::new();
    let browser = computer.browser(bank);
    computer.bcol(&["status"]).assert().success();

    // It could also be killed, which leaves the session file behind.
    drop(browser);

    computer
        .bcol(&["accounts"])
        .assert()
        .code(3)
        .stderr(contains("bcol login"));
    assert!(computer.store().load().unwrap().is_none());
}

/// Uses stand-ins for the programs of the desktop, to leave the real one alone.
#[cfg(unix)]
#[test]
fn installing_the_extension_opens_the_browser_and_copies_the_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let computer = Computer::new();
    let programs = computer.home.path().join("programs");
    fs::create_dir(&programs).unwrap();
    let record = r#"echo "$*" >> "$BCOL_TEST_HOME/opened""#;
    let copy = r#"cat > "$BCOL_TEST_HOME/copied""#;
    for (name, script) in [
        ("open", record),
        ("xdg-open", record),
        ("microsoft-edge-stable", record),
        ("pbcopy", copy),
        ("wl-copy", copy),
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

    let read = |name| fs::read_to_string(computer.home.path().join(name)).unwrap();
    let extension = Paths::under(computer.home.path()).extension_dir();
    assert_eq!(read("copied"), extension.to_str().unwrap());
    // On Linux, `bcol` does not wait for the browser.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !read("opened").contains("edge://extensions") {
        assert!(Instant::now() < deadline, "opened only: {}", read("opened"));
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn lists_accounts_in_every_format() {
    let computer = Computer::new();
    let _browser = computer.browser(bank);

    computer
        .bcol(&["accounts"])
        .assert()
        .success()
        .stdout(contains(SAVINGS).and(contains("$1.234.567,89")))
        .stdout(
            contains("*4321")
                .and(contains("$250.000,50"))
                .and(contains("$12,50 USD")),
        );
    computer
        .bcol(&["accounts", "--format", "csv"])
        .assert()
        .success()
        .stdout(
            "number,name,kind,currency,available,total,owed,owed_usd\n\
             10000001234,Viajes,savings,COP,1234567.89,,,\n\
             20000005678,,checking,COP,50000,,,\n\
             *4321,VISA DE PRUEBA,credit_card,COP,3000000,,250000.5,12.5\n",
        )
        .stderr(contains("your other products: Producto nuevo."));
    let output = computer
        .bcol(&["balance", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([
            {
                "account": "1234",
                "name": "Viajes",
                "kind": "savings",
                "currency": "COP",
                "available": 1_234_567.89,
                "total": null,
                "owed": null,
                "owed_usd": null,
            },
            {
                "account": "5678",
                "name": null,
                "kind": "checking",
                "currency": "COP",
                "available": 50_000,
                "total": null,
                "owed": null,
                "owed_usd": null,
            },
            {
                "account": "4321",
                "name": "VISA DE PRUEBA",
                "kind": "credit_card",
                "currency": "COP",
                "available": 3_000_000,
                "total": null,
                "owed": 250_000.5,
                "owed_usd": 12.5,
            },
        ])
    );
}

#[test]
fn lists_every_page_of_movements() {
    let computer = Computer::new();
    let _browser = computer.browser(bank);
    let range = ["--from", "2026-01-01", "--to", "2026-01-31"];

    computer
        .bcol(&[&["transactions", "1234", "--format", "csv"], &range[..]].concat())
        .assert()
        .success()
        .stdout(
            "date,description,amount,reference\n\
             2026-01-31,PAGO DE NOMINA,3000000,9990004321\n\
             2026-01-15,COMPRA EN CAFE,-12500.5,\n\
             2026-01-14,COMPRA EN LIBRERIA,-40000,\n\
             2026-01-10,PAGO DE SERVICIOS,-85000,\n\
             2026-01-02,ABONO INTERESES,150.5,\n\
             2026-01-01,RETIRO EN CAJERO,-200000,\n",
        )
        .stderr(contains("last 4 months"));
    computer
        .bcol(&[&["transactions", "1234"], &range[..]].concat())
        .assert()
        .success()
        .stdout(contains("Net $2.662.650,00").and(contains('\u{1b}').not()));
}

#[test]
fn failures_have_their_own_exit_code() {
    let computer = Computer::new();
    for wrong in [&["12"][..], &["1234", "--from", "2999-01-01"]] {
        computer
            .bcol(&[&["transactions"], wrong].concat())
            .assert()
            .code(2);
    }
    let accounts = |code: i32, explanation: &str| {
        computer
            .bcol(&["accounts"])
            .assert()
            .code(code)
            .stdout("")
            .stderr(contains(explanation));
    };
    accounts(3, "there is no active session");

    let browser = computer.browser(|_| (403, "<html>Access denied</html>".into()));
    accounts(1, "HTTP 403");
    drop(browser);

    let mut browser = computer.browser(|_| (401, json!({})));
    accounts(3, "the session ended");
    assert!(browser.is_dismissed());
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

#[test]
fn serves_read_only_tools_over_mcp() {
    let computer = Computer::new();
    let _browser = computer.browser(bank);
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
    for private in [SAVINGS, "TITULAR"] {
        assert!(!accounts.to_string().contains(private), "{accounts}");
    }
    let first = &accounts["structuredContent"]["accounts"][0];
    assert_eq!(first["account"], "1234");
    assert_eq!(first["available"], json!(1_234_567.89));
    let card = &accounts["structuredContent"]["accounts"][2];
    assert_eq!(card["kind"], "credit_card");
    assert_eq!(card["owed"], json!(250_000.5));
    let others = &accounts["structuredContent"]["other_products"];
    assert_eq!(*others, json!(["Producto nuevo"]));

    let statement = assistant.call(
        "get_transactions",
        json!({"account": "1234", "from": "2026-01-01", "to": "2026-01-31"}),
    );
    assert!(!statement.to_string().contains(PHONE), "{statement}");
    let statement = &statement["structuredContent"];
    assert_eq!(statement["transactions"].as_array().unwrap().len(), 6);
    assert_eq!(statement["transactions"][0]["reference"], "*4321");
    assert_eq!(statement["money_out"], json!(337_500.5));
    assert_eq!(statement["net"], json!(2_662_650));
    let note = statement["note"].as_str().unwrap();
    assert!(note.contains("last 4 months"), "{note}");

    let status = assistant.call("session_status", json!({}));
    assert_eq!(status["structuredContent"], json!({"connected": true}));
    assistant.disconnect();
}

#[test]
fn mcp_tells_the_assistant_how_to_recover() {
    let computer = Computer::new();
    let mut assistant = Assistant::connect(&computer);

    let status = assistant.call("session_status", json!({}));
    assert_eq!(status["structuredContent"], json!({"connected": false}));

    let accounts = assistant.call("get_accounts", json!({}));
    assert_eq!(accounts["isError"], true);
    let text = accounts["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("bcol login"), "{text}");

    let bad_date = json!({"account": "1234", "from": "yesterday"});
    let transactions = assistant.call("get_transactions", bad_date);
    assert_eq!(transactions["isError"], true);
    assistant.disconnect();
}
