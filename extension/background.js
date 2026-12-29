// Lets the `bcol` command on this computer read the customer's accounts.
//
// The bank only answers its own web app. So, once the customer has logged in,
// this extension makes the requests `bcol` needs from the tab where the bank
// is open, with the headers the web app uses there. Those headers stay in
// memory, and never leave the browser.
//
// It never contacts another server. It serves `bcol` only after someone runs
// `bcol login`, and only with the requests listed below. The one page it changes
// is the login form, for customers who saved their password: see login.js.

const NATIVE_HOST = "io.github.jruedaq.bcol";

/** Changes along with the messages exchanged with `bcol`. */
const PROTOCOL = 4;

/** The bank ends idle sessions sooner than this. */
const IDLE_LIMIT_MS = 10 * 60 * 1000;

const API = "https://canalpersonas-ext.apps.bancolombia.com/super-svp/api/v1/security-filters";
const DEPOSITS = "/ch-ms-deposits";
const CARDS = "/ch-ms-transactional-creditcard-consult";
const FUNDS = "/ds-ms-funds";
const CUSTOMER_DATA = { urls: [DEPOSITS, CARDS, FUNDS].map((service) => `${API}${service}/*`) };

/** The bank's code for the company that manages the funds. */
const FUND_MANAGER = "00530";

/** All that `bcol` can ask the bank for: method, path and body. */
const REQUESTS = {
  accounts: () => ["GET", `${DEPOSITS}/hybrid/accounts/customization/consolidated-balance`],
  cards: () => [
    "POST",
    `${CARDS}/credit-card/list-cards`,
    { data: { pagination: { pageSize: 20, lastCard: "" } } },
  ],
  funds: () => [
    "POST",
    `${FUNDS}/information/customization/funds?pageNumber=1&pageSize=100`,
    { entityId: FUND_MANAGER },
  ],
  transactions: ({ number, type, from, to, page }) => [
    "POST",
    `${DEPOSITS}/account/transactions`,
    {
      account: { number, type },
      pagination: { key: page },
      filter: {
        dateFrom: from.replaceAll("-", "/"),
        dateTo: to.replaceAll("-", "/"),
        description: "",
      },
    },
  ],
};

/** Headers the browser writes by itself, besides those that start with `sec-`. */
const BROWSER_HEADERS = new Set([
  "accept-encoding",
  "accept-language",
  "cache-control",
  "connection",
  "content-length",
  "dnt",
  "host",
  "origin",
  "pragma",
  "priority",
  "referer",
  "te",
  "user-agent",
]);

/** Headers the web app writes anew for each request. */
const FRESH_HEADERS = {
  "message-id": () => crypto.randomUUID(),
  // The time in Colombia, such as 2026-01-31 08:05:09:042.
  "request-timestamp": () => {
    const [day, time] = new Date(Date.now() - 5 * 60 * 60 * 1000).toISOString().split("T");
    return `${day} ${time.replace(".", ":").replace("Z", "")}`;
  },
};

/** Requests of the web app still waiting for an answer, by request ID. */
const pending = new Map();

/** The addresses this extension is requesting, with the status of the answer. */
const requesting = new Map();

/** What was requested, without digits, to find out what the bank changed. */
const activity = new Set();

/** The last request the bank accepted: from which page, and with which headers. */
let accepted;

/** The connection with `bcol`, open from the login until the session ends. */
let port;

let idleTimer;

chrome.webRequest.onSendHeaders.addListener(
  ({ requestId, method, url, tabId, documentId, initiator, requestHeaders }) => {
    // The requests of this extension already copy one of the web app.
    if (method === "OPTIONS" || requesting.has(url)) return;
    pending.set(requestId, { tabId, documentId, initiator, ...copy(requestHeaders) });
  },
  CUSTOMER_DATA,
  // Without "extraHeaders" the browser does not mention the cookies.
  ["requestHeaders", "extraHeaders"],
);

chrome.webRequest.onHeadersReceived.addListener(({ method, url, statusCode }) => {
  if (requesting.has(url)) requesting.set(url, statusCode);
  const path = new URL(url).pathname.replaceAll(/\d/g, "#");
  activity.add(`${method} ${path} ${statusCode}`);
}, CUSTOMER_DATA);

chrome.webRequest.onCompleted.addListener(({ requestId, statusCode }) => {
  const request = pending.get(requestId);
  pending.delete(requestId);
  // An accepted request proves that its headers belong to a working session.
  if (!request || !isSuccess(statusCode)) return;
  accepted = request;
  waitForNext();
  if (!port) connect();
}, CUSTOMER_DATA);

chrome.webRequest.onErrorOccurred.addListener(({ requestId }) => {
  pending.delete(requestId);
}, CUSTOMER_DATA);

chrome.tabs.onRemoved.addListener((tabId) => {
  if (tabId === accepted?.tabId) end();
});

chrome.runtime.onMessage.addListener((message, _sender, answer) => {
  if (message !== "login") return;
  askPassword().then(answer);
  // The answer comes later.
  return true;
});

/**
 * Asks `bcol` for the saved username and password. There is no answer unless
 * someone ran `bcol login` and the customer approves.
 */
function askPassword() {
  return new Promise((resolve) => {
    const opened = chrome.runtime.connectNative(NATIVE_HOST);
    opened.onMessage.addListener(({ status, message, ...credentials }) => {
      if (status === "error") show("!", `bcol could not log in: ${message}`);
      resolve(status === "approved" ? credentials : undefined);
      opened.disconnect();
    });
    opened.onDisconnect.addListener(() => {
      // Reading it keeps the browser from reporting it as a mistake.
      void chrome.runtime.lastError;
      resolve();
    });
    opened.postMessage({ protocol: PROTOCOL, purpose: "login" });
  });
}

/** Starts `bcol`, which only stays if someone ran `bcol login`. */
function connect() {
  let answered = false;
  const opened = chrome.runtime.connectNative(NATIVE_HOST);
  port = opened;
  opened.onMessage.addListener(async ({ status, message, id, ...question }) => {
    answered = true;
    if (status) return update(status, message);
    const answer = await ask(question);
    if (answer && port === opened) opened.postMessage({ id, ...answer });
  });
  opened.onDisconnect.addListener(() => {
    // The browser reports here that `bcol` is missing or failed to start.
    const cause = chrome.runtime.lastError?.message;
    if (port !== opened) return;
    end();
    if (answered) return;
    console.warn(cause);
    show("!", "bcol did not answer. Run `bcol extension install` in your terminal.");
  });
  opened.postMessage({ protocol: PROTOCOL });
}

function update(status, message) {
  if (status === "connected") {
    show("✓", "bcol can read your accounts while the bank's tab stays open.");
    return;
  }
  // Nobody ran `bcol login`, the session is over, or there was an error.
  end();
  if (status === "error") show("!", `bcol could not connect: ${message}`);
}

/** Returns the bank's answer, or nothing if its page is gone. */
async function ask({ query, ...details }) {
  if (!accepted) return;
  const { credentials, headers } = accepted;
  if (query === "activity") {
    const body = { requests: [...activity], headers: Object.keys(headers), credentials };
    return { status: 200, body: JSON.stringify(body) };
  }
  if (!Object.hasOwn(REQUESTS, query)) return { failure: `unknown query: ${query}` };

  const [method, path, body] = REQUESTS[query](details);
  const url = API + path;
  const init = { method, credentials, headers: { ...headers } };
  for (const [name, renew] of Object.entries(FRESH_HEADERS)) {
    if (name in headers) init.headers[name] = renew();
  }
  if (body) {
    init.headers["content-type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  requesting.set(url, undefined);
  try {
    const [{ result }] = await chrome.scripting.executeScript({
      target: await pageOf(accepted),
      func: fetchFromPage,
      args: [url, init],
    });
    const status = result.status ?? requesting.get(url);
    if (isSuccess(status)) waitForNext();
    // Pages cannot read some rejections, such as those of a firewall.
    else if (result.failure && status) return { status, body: "" };
    return result;
  } catch (error) {
    console.warn(error);
    end();
    show("!", `bcol lost the bank's page: ${error.message}`);
  } finally {
    requesting.delete(url);
  }
}

/** Finds the page that made a request. Those of its service worker have no tab. */
async function pageOf({ tabId, documentId, initiator }) {
  if (tabId >= 0) return { tabId, documentIds: [documentId] };
  const tabs = await chrome.tabs.query({ url: `${initiator}/*` });
  if (!tabs.length) throw new Error("its tab is closed");
  return { tabId: tabs.at(-1).id };
}

/** Takes what the web app adds to its requests. The browser writes the rest. */
function copy(requestHeaders) {
  const headers = {};
  let credentials = "omit";
  for (const { name, value } of requestHeaders) {
    const key = name.toLowerCase();
    if (key === "cookie") credentials = "include";
    else if (value === undefined || key.startsWith("sec-") || BROWSER_HEADERS.has(key)) continue;
    else headers[key] = value;
  }
  return { credentials, headers };
}

function isSuccess(status) {
  return status >= 200 && status < 300;
}

/** Runs in the bank's tab, so the request is one more of that page. */
async function fetchFromPage(url, init) {
  try {
    const signal = AbortSignal.timeout(30_000);
    const response = await fetch(url, { ...init, redirect: "error", signal });
    return { status: response.status, body: await response.text() };
  } catch (error) {
    return { failure: String(error) };
  }
}

/** Forgets the session unless the bank accepts another request soon enough. */
function waitForNext() {
  clearTimeout(idleTimer);
  idleTimer = setTimeout(end, IDLE_LIMIT_MS);
}

/** Forgets the session. */
function end() {
  port?.disconnect();
  port = undefined;
  accepted = undefined;
  activity.clear();
  clearTimeout(idleTimer);
  show("", chrome.runtime.getManifest().action.default_title);
}

function show(badge, title) {
  chrome.action.setBadgeText({ text: badge });
  chrome.action.setTitle({ title });
}
