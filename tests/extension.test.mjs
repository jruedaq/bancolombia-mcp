// Runs the extension's script with a simulated browser.
// Usage: node --test tests/extension.test.mjs

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createContext, runInContext } from "node:vm";

const read = (name) => readFileSync(new URL(`../extension/${name}`, import.meta.url), "utf8");

const HEADERS = [{ name: "Authorization", value: "Bearer fake-token" }];

/** Starts the script. `answer` plays the part of `bcol`. */
function start(answer = () => ({ status: "saved" })) {
  const listeners = {};
  const urls = {};
  const delivered = [];
  const shown = {};
  const event = (name) => ({
    addListener(listener, filter) {
      listeners[name] = listener;
      urls[name] = filter.urls;
    },
  });
  const chrome = {
    webRequest: {
      onSendHeaders: event("sent"),
      onCompleted: event("completed"),
      onErrorOccurred: event("failed"),
    },
    runtime: {
      async sendNativeMessage(host, message) {
        delivered.push({ host, message });
        return answer();
      },
    },
    action: {
      async setBadgeText({ text }) {
        shown.badge = text;
      },
      async setTitle({ title }) {
        shown.title = title;
      },
    },
  };
  runInContext(read("background.js"), createContext({ chrome, console: { warn() {} } }));
  return { ...listeners, urls, delivered, shown };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("delivers the headers of an accepted request once", async () => {
  const extension = start();

  extension.sent({ requestId: "1", method: "GET", requestHeaders: HEADERS });
  assert.equal(extension.delivered.length, 0);
  extension.completed({ requestId: "1", statusCode: 200 });
  extension.completed({ requestId: "1", statusCode: 200 });
  await settle();

  assert.equal(extension.delivered.length, 1);
  assert.equal(extension.delivered[0].host, "io.github.jruedaq.bcol");
  assert.deepEqual({ ...extension.delivered[0].message }, { headers: HEADERS });
  assert.equal(extension.shown.badge, "✓");
});

test("delivers nothing from rejected, failed or preflight requests", async () => {
  const extension = start();

  extension.sent({ requestId: "1", method: "GET", requestHeaders: HEADERS });
  extension.completed({ requestId: "1", statusCode: 401 });
  extension.sent({ requestId: "2", method: "GET", requestHeaders: HEADERS });
  extension.failed({ requestId: "2" });
  extension.completed({ requestId: "2", statusCode: 200 });
  extension.sent({ requestId: "3", method: "OPTIONS", requestHeaders: [] });
  extension.completed({ requestId: "3", statusCode: 200 });
  await settle();

  assert.equal(extension.delivered.length, 0);
});

test("shows nothing when bcol did not ask for a session", async () => {
  const extension = start(() => ({ status: "ignored" }));

  extension.sent({ requestId: "1", method: "GET", requestHeaders: HEADERS });
  extension.completed({ requestId: "1", statusCode: 200 });
  await settle();

  assert.deepEqual(extension.shown, {});
});

test("explains what went wrong", async () => {
  const failures = [
    [() => ({ status: "error", message: "disco lleno" }), /disco lleno/],
    [
      () => {
        throw new Error("Specified native messaging host not found.");
      },
      /bcol extension instalar/,
    ],
  ];
  for (const [answer, explanation] of failures) {
    const extension = start(answer);

    extension.sent({ requestId: "1", method: "GET", requestHeaders: HEADERS });
    extension.completed({ requestId: "1", statusCode: 200 });
    await settle();

    assert.equal(extension.shown.badge, "!");
    assert.match(extension.shown.title, explanation);
  }
});

test("asks for no more access than it needs", () => {
  const manifest = JSON.parse(read("manifest.json"));

  assert.deepEqual(manifest.permissions, ["nativeMessaging", "webRequest"]);
  assert.deepEqual(manifest.host_permissions, ["https://*.apps.bancolombia.com/*"]);
  assert.equal(manifest.content_scripts, undefined);
  for (const urls of Object.values(start().urls)) {
    assert.ok(urls.every((url) => url.endsWith("/security-filters/ch-ms-deposits/*")));
  }
});
