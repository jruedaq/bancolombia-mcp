// Runs the extension's script with a simulated browser and bank.
// Usage: node --test tests/extension.test.mjs

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createContext, runInContext, runInNewContext } from "node:vm";

const read = (name) => readFileSync(new URL(`../extension/${name}`, import.meta.url), "utf8");
const manifest = JSON.parse(read("manifest.json"));

const API = "https://canalpersonas-ext.apps.bancolombia.com/super-svp/api/v1/security-filters";
const DEPOSITS = `${API}/ch-ms-deposits`;
const CARDS = `${API}/ch-ms-transactional-creditcard-consult`;
const FUNDS = `${API}/ds-ms-funds`;
const ACCOUNTS = `${DEPOSITS}/hybrid/accounts/customization/consolidated-balance`;
const HEADERS = [
  { name: "Accept", value: "application/json" },
  { name: "Authorization", value: "Bearer fake-token" },
  { name: "Cookie", value: "sid=fake-cookie" },
  { name: "message-id", value: "old-id" },
  { name: "Origin", value: "https://svpersonas.apps.bancolombia.com" },
  { name: "request-timestamp", value: "old-time" },
  { name: "sec-ch-ua", value: "fake" },
  { name: "session-tracker", value: "fake-tracker" },
  { name: "User-Agent", value: "Mozilla/5.0" },
];

/** Where the web app makes its requests from. */
const PAGE = { tabId: 7, documentId: "document", initiator: "https://svpersonas.test" };

const plain = (value) => JSON.parse(JSON.stringify(value));
const settle = () => new Promise((resolve) => setImmediate(resolve));

class Browser {
  listeners = {};
  filters = [];
  ports = [];
  targets = [];
  requests = [];
  tabs = [];
  lastRequest = 0;
  badge = "";
  title = manifest.action.default_title;

  /**
   * `bank` answers the requests that the extension makes. Pages cannot read the
   * answers marked as `hidden`, which are those without CORS headers.
   */
  constructor(bank = () => ({ status: 200, body: "{}" })) {
    const event = (name) => ({
      addListener: (listener, filter) => {
        this.listeners[name] = listener;
        if (filter) this.filters.push(...filter.urls);
      },
    });
    const fetch = async (url, init) => {
      this.requests.push({ url, ...init });
      const { status, body, hidden } = bank(url, init);
      const headers = Object.entries(init.headers).map(([name, value]) => ({ name, value }));
      this.transfer({ ...PAGE, method: init.method, url }, headers, status, hidden);
      if (hidden || !status) throw new TypeError("Failed to fetch");
      return { status, text: async () => body };
    };
    const chrome = {
      action: {
        setBadgeText: ({ text }) => (this.badge = text),
        setTitle: ({ title }) => (this.title = title),
      },
      runtime: {
        connectNative: (host) => this.connect(host),
        getManifest: () => manifest,
        onMessage: event("message"),
      },
      scripting: {
        executeScript: async ({ target, func, args }) => {
          if (this.pageIsGone) throw new Error("No tab with id: 7");
          this.targets.push(plain(target));
          // The real one also takes the function out of its surroundings.
          const alone = runInNewContext(`(${func})`, { fetch, AbortSignal });
          return [{ result: await alone(...plain(args)) }];
        },
      },
      tabs: {
        onRemoved: event("tabRemoved"),
        query: async ({ url }) => this.tabs.filter((tab) => tab.url.startsWith(url.slice(0, -1))),
      },
      webRequest: {
        onSendHeaders: event("sent"),
        onHeadersReceived: event("received"),
        onCompleted: event("completed"),
        onErrorOccurred: event("failed"),
      },
    };
    const setTimeout = (callback) => (this.whenIdle = callback);
    const globals = { chrome, console: { warn() {} }, crypto, URL, setTimeout, clearTimeout() {} };
    runInContext(read("background.js"), createContext(globals));
  }

  connect(host) {
    const port = { host, open: true, sent: [], disconnect: () => (port.open = false) };
    port.postMessage = (message) => port.sent.push(plain(message));
    port.onMessage = { addListener: (listener) => (port.receive = listener) };
    port.onDisconnect = { addListener: (listener) => (port.break = listener) };
    this.ports.push(port);
    return port;
  }

  /** Tells the extension about a request, with the events of real browsers. */
  transfer(request, requestHeaders, statusCode, hidden) {
    const details = { ...request, requestId: String(++this.lastRequest) };
    this.listeners.sent({ ...details, requestHeaders });
    if (statusCode) this.listeners.received({ ...details, statusCode });
    if (statusCode && !hidden) this.listeners.completed({ ...details, statusCode });
    else this.listeners.failed(details);
  }

  /** The web app makes a request, and the bank answers it. */
  request({ status = 200, method = "GET", headers = HEADERS, ...page } = {}) {
    this.transfer({ ...PAGE, method, url: ACCOUNTS, ...page }, headers, status);
  }

  /** The login page asks for a password. Returns the answer and how `bcol` gives it. */
  askPassword() {
    const answer = new Promise((resolve) => {
      assert.equal(this.listeners.message("login", {}, resolve), true);
    });
    return { answer, port: this.ports.at(-1) };
  }

  /** Someone ran `bcol login`, and the customer logged in. */
  login(page) {
    this.request(page);
    this.ports[0].receive({ status: "connected" });
    return this.ports[0];
  }
}

/** An element that only `selector` finds. The page can still change its `children`. */
function element(selector, children, properties) {
  const all = (parent) => parent.flatMap((child) => [child, ...all(child.children)]);
  return {
    selector,
    children,
    querySelectorAll: (wanted) =>
      all(children).filter(({ selector }) => wanted === "*" || wanted === selector),
    ...properties,
  };
}

/** The bank's login page, where `answer` is what the extension gets from `bcol`. */
class LoginPage {
  asked = 0;
  clicks = 0;
  events = [];
  clock = 0;
  username = this.field("username");
  password = this.field("password");
  submit = element("button.bc-button-primary", [], {
    disabled: true,
    click: () => this.clicks++,
  });
  card = element("bc-card-authentication", [this.submit]);
  children = [this.username, this.password, this.card];

  constructor(answer = async () => ({ username: "fake-user", password: "0000" })) {
    this.answer = answer;
  }

  field(name) {
    const dispatchEvent = ({ type, bubbles }) => {
      this.events.push([name, type, field.value, bubbles]);
      // The page checks both fields whenever one changes.
      if (type === "input") this.submit.disabled = !this.isComplete();
    };
    const methods = { value: "", dispatchEvent, focus() {}, blur() {} };
    const field = element(`input#${name}`, [], methods);
    return field;
  }

  isComplete() {
    return this.username.value !== "" && this.password.value.length === 4;
  }

  /** Runs the extension's script until it finishes, without the real waits. */
  async open() {
    const sendMessage = (message) => {
      assert.equal(message, "login");
      this.asked++;
      return this.answer(this);
    };
    const globals = {
      chrome: { runtime: { sendMessage } },
      Date: { now: () => this.clock },
      document: element("", this.children),
      Event,
      setTimeout: (callback, delay) => {
        this.clock += delay;
        setImmediate(callback);
      },
    };
    await runInNewContext(read("login.js"), globals);
    let last;
    do {
      last = this.clock;
      for (let turn = 0; turn < 5; turn++) await settle();
    } while (this.clock !== last);
  }
}

/** Asks as `bcol` does, and returns the answer of the extension. */
async function ask(port, question) {
  port.receive({ id: 5, ...question });
  await settle();
  return port.sent.at(-1);
}

test("connects once when the bank accepts a request", () => {
  const browser = new Browser();

  browser.request();
  browser.request();

  assert.equal(browser.ports.length, 1);
  assert.equal(browser.ports[0].host, "io.github.jruedaq.bcol");
  assert.deepEqual(browser.ports[0].sent, [{ protocol: 4 }]);
  assert.equal(browser.badge, "");
  browser.ports[0].receive({ status: "connected" });
  assert.equal(browser.badge, "✓");
});

test("does not connect after rejected, failed or preflight requests", () => {
  const browser = new Browser();

  browser.request({ status: 401 });
  browser.request({ status: null });
  browser.request({ method: "OPTIONS" });

  assert.equal(browser.ports.length, 0);
});

test("forgets the session when nobody ran bcol login", async () => {
  const browser = new Browser();

  browser.request();
  const [port] = browser.ports;
  port.receive({ status: "ignored" });
  await ask(port, { query: "accounts" });

  assert.equal(port.open, false);
  assert.equal(browser.badge, "");
  assert.deepEqual(port.sent, [{ protocol: 4 }]);
  assert.equal(browser.requests.length, 0);
  browser.request();
  assert.equal(browser.ports.length, 2);
});

test("asks for the accounts from the bank's page, as the web app does", async () => {
  const browser = new Browser(() => ({ status: 200, body: "fake accounts" }));
  const port = browser.login();

  const answer = await ask(port, { query: "accounts" });

  assert.deepEqual(answer, { id: 5, status: 200, body: "fake accounts" });
  assert.deepEqual(browser.targets, [{ tabId: 7, documentIds: ["document"] }]);
  const [{ url, method, credentials, redirect, headers }] = browser.requests;
  assert.deepEqual([url, method, credentials, redirect], [ACCOUNTS, "GET", "include", "error"]);
  const { "message-id": id, "request-timestamp": time, ...others } = headers;
  assert.deepEqual({ ...others }, {
    accept: "application/json",
    authorization: "Bearer fake-token",
    "session-tracker": "fake-tracker",
  });
  assert.match(id, /^[\da-f-]{36}$/);
  assert.match(time, /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d:\d{3}$/);
});

test("sends cookies only if the web app does", async () => {
  const headers = HEADERS.filter(({ name }) => name !== "Cookie");
  const browser = new Browser();

  await ask(browser.login({ headers }), { query: "accounts" });

  assert.equal(browser.requests[0].credentials, "omit");
});

test("asks for the transactions of one account", async () => {
  const browser = new Browser();
  const port = browser.login();

  await ask(port, {
    query: "transactions",
    number: "10000001234",
    type: "CUENTA_DE_AHORRO",
    from: "2026-01-01",
    to: "2026-01-31",
    page: 2,
  });

  const [{ url, method, headers, body }] = browser.requests;
  assert.deepEqual([url, method], [`${DEPOSITS}/account/transactions`, "POST"]);
  assert.equal(headers["content-type"], "application/json");
  assert.deepEqual(JSON.parse(body), {
    account: { number: "10000001234", type: "CUENTA_DE_AHORRO" },
    pagination: { key: 2 },
    filter: { dateFrom: "2026/01/01", dateTo: "2026/01/31", description: "" },
  });
});

test("asks for the credit cards and the funds", async () => {
  const browser = new Browser();
  const port = browser.login();

  await ask(port, { query: "cards" });
  await ask(port, { query: "funds" });

  const requests = browser.requests.map(({ url, method, body }) => [method, url, JSON.parse(body)]);
  assert.deepEqual(requests, [
    [
      "POST",
      `${CARDS}/credit-card/list-cards`,
      { data: { pagination: { pageSize: 20, lastCard: "" } } },
    ],
    [
      "POST",
      `${FUNDS}/information/customization/funds?pageNumber=1&pageSize=100`,
      { entityId: "00530" },
    ],
  ]);
});

test("makes no other request", async () => {
  const browser = new Browser();
  const port = browser.login();

  for (const query of ["transfer", "constructor", "__proto__", undefined]) {
    assert.match((await ask(port, { query })).failure, /unknown query/);
  }

  assert.equal(browser.requests.length, 0);
});

test("copies the requests of the web app, not its own", async () => {
  const browser = new Browser();
  const port = browser.login();
  const search = { query: "transactions", from: "2026-01-01", to: "2026-01-31" };

  await ask(port, search);
  await ask(port, { query: "accounts" });

  const [first, second] = browser.requests;
  assert.equal(first.headers["content-type"], "application/json");
  assert.equal(second.headers["content-type"], undefined);
});

test("tells bcol why there is no answer", async () => {
  const cases = [
    [{ status: 409, body: "why" }, { status: 409, body: "why" }],
    [{ status: 403, body: "why", hidden: true }, { status: 403, body: "" }],
    [{}, { failure: "TypeError: Failed to fetch" }],
  ];
  for (const [response, expected] of cases) {
    const browser = new Browser(() => response);
    const port = browser.login();

    const answer = await ask(port, { query: "accounts" });

    assert.deepEqual(answer, { id: 5, ...expected });
    assert.equal(port.open, true);
  }
});

test("describes the activity of the web app without its secrets", async () => {
  const browser = new Browser();
  const port = browser.login();

  const { body } = await ask(port, { query: "activity" });

  const { requests, headers, credentials } = JSON.parse(body);
  const path = new URL(ACCOUNTS).pathname.replace("v1", "v#");
  assert.deepEqual(requests, [`GET ${path} 200`]);
  assert.ok(headers.includes("authorization"));
  assert.equal(credentials, "include");
  assert.doesNotMatch(body, /fake/);
});

test("finds the page of a request made by its service worker", async () => {
  const browser = new Browser();
  browser.tabs = [
    { id: 3, url: "https://other.test/" },
    { id: 4, url: "https://svpersonas.test/home" },
  ];
  const port = browser.login({ tabId: -1, documentId: undefined });

  await ask(port, { query: "accounts" });

  assert.deepEqual(browser.targets, [{ tabId: 4 }]);
});

test("ends the session along with the page, the login or bcol", async () => {
  const endings = {
    "the tab was closed": (browser) => browser.listeners.tabRemoved(7),
    "bcol logout": (_, port) => port.receive({ status: "closed" }),
    "nobody used it": (browser) => browser.whenIdle(),
    "bcol stopped": (_, port) => port.break(),
  };
  for (const [name, finish] of Object.entries(endings)) {
    const browser = new Browser();
    const port = browser.login();
    browser.listeners.tabRemoved(8);
    assert.equal(port.open, true, name);

    await finish(browser, port);

    assert.equal(port.open, false, name);
    assert.equal(browser.badge, "", name);
    browser.request();
    assert.equal(browser.ports.length, 2, name);
  }
});

test("explains what went wrong", async () => {
  const failures = [
    [(_, port) => port.receive({ status: "error", message: "disk full" }), /disk full/],
    [(_, port) => port.break(), /bcol extension install/],
    [
      (browser, port) => {
        browser.pageIsGone = true;
        port.receive({ status: "connected" });
        return ask(port, { query: "accounts" });
      },
      /lost the bank's page: No tab/,
    ],
  ];
  for (const [fail, explanation] of failures) {
    const browser = new Browser();
    browser.request();

    await fail(browser, browser.ports[0]);

    assert.equal(browser.badge, "!");
    assert.match(browser.title, explanation);
    assert.equal(browser.ports[0].open, false);
  }
});

test("gets the saved password from bcol when the customer approves", async () => {
  const browser = new Browser();
  const { answer, port } = browser.askPassword();
  assert.equal(port.host, "io.github.jruedaq.bcol");
  assert.deepEqual(port.sent, [{ protocol: 4, purpose: "login" }]);

  port.receive({ status: "approved", username: "fake-user", password: "0000" });

  assert.deepEqual(plain(await answer), { username: "fake-user", password: "0000" });
  assert.equal(port.open, false);
  assert.equal(browser.badge, "");
  browser.request();
  assert.deepEqual(browser.ports[1].sent, [{ protocol: 4 }]);
});

test("gets no password otherwise", async () => {
  const refusals = {
    ignored: [(port) => port.receive({ status: "ignored" }), ""],
    error: [(port) => port.receive({ status: "error", message: "no keychain" }), "!"],
    stopped: [(port) => port.break(), ""],
  };
  for (const [name, [refuse, badge]] of Object.entries(refusals)) {
    const browser = new Browser();
    const { answer, port } = browser.askPassword();

    refuse(port);

    assert.equal(await answer, undefined, name);
    assert.equal(browser.badge, badge, name);
  }
});

test("logs in with the saved password", async () => {
  const page = new LoginPage();

  await page.open();

  assert.deepEqual(page.events, [
    ["username", "input", "fake-user", true],
    ["username", "change", "fake-user", true],
    ["password", "input", "0000", true],
    ["password", "change", "0000", true],
  ]);
  assert.deepEqual([page.asked, page.clicks], [1, 1]);
});

test("finds the login form inside web components", async () => {
  const page = new LoginPage();
  const { username, password, submit } = page;
  const inputs = element("", [element("bc-input", [], { shadowRoot: element("", [password]) })]);
  const card = element("bc-card-authentication", [], { shadowRoot: element("", [submit]) });
  page.children = [username, inputs, card];

  await page.open();

  assert.deepEqual([page.asked, page.clicks], [1, 1]);
});

test("waits for the login form", async () => {
  const page = new LoginPage();
  const last = page.children.pop();
  const opened = page.open();
  await settle();
  assert.equal(page.asked, 0);

  page.children.push(last);
  await opened;

  assert.deepEqual([page.asked, page.clicks], [1, 1]);
});

test("does not ask for the password if the form is not the expected one", async () => {
  const changes = {
    "no form": (page) => (page.children = []),
    "two forms": (page) => page.children.push(...page.children),
    "no password": (page) => page.children.splice(1, 1),
    "two buttons": (page) => page.card.children.push(page.submit),
    "another button": (page) => (page.card.selector = "bc-other-card"),
    "someone typed": (page) => (page.username.value = "someone"),
  };
  for (const [name, change] of Object.entries(changes)) {
    const page = new LoginPage();
    change(page);

    await page.open();

    assert.deepEqual([page.asked, page.clicks, page.events.length], [0, 0, 0], name);
  }
});

test("leaves the form to the customer", async () => {
  const saved = { username: "fake-user", password: "0000" };
  const declined = new LoginPage(async () => undefined);
  const typedMeanwhile = new LoginPage(async (page) => {
    page.password.value = "12";
    return saved;
  });
  for (const page of [declined, typedMeanwhile]) {
    await page.open();
    assert.deepEqual([page.asked, page.clicks, page.events.length], [1, 0, 0]);
  }

  const rejected = new LoginPage(async () => ({ ...saved, password: "wrong" }));
  await rejected.open();
  assert.deepEqual([rejected.asked, rejected.clicks], [1, 0]);
});

test("asks for no more access than it needs", () => {
  assert.deepEqual(manifest.permissions, ["nativeMessaging", "scripting", "webRequest"]);
  assert.deepEqual(manifest.host_permissions, ["https://*.apps.bancolombia.com/*"]);
  const matches = ["https://svpersonas.apps.bancolombia.com/autenticacion*"];
  assert.deepEqual(manifest.content_scripts, [{ matches, js: ["login.js"] }]);
  const services = [DEPOSITS, CARDS, FUNDS].map((service) => `${service}/*`);
  assert.deepEqual([...new Set(new Browser().filters)], services);
});
