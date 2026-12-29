// Hands the banking session over to the `bcol` command on this computer.
//
// It only observes the requests the bank's web app makes to load the
// customer's own products, which happen after the login is complete. It never
// sees the login form, changes a page, or contacts any server: the only place
// it talks to is `bcol`, which ignores the message unless `bcol login` is
// waiting for it.

const NATIVE_HOST = "io.github.jruedaq.bcol";
const CUSTOMER_DATA = {
  urls: [
    "https://canalpersonas-ext.apps.bancolombia.com/super-svp/api/v1/security-filters/ch-ms-deposits/*",
  ],
};

/** Headers of the requests still waiting for an answer, by request ID. */
const pending = new Map();

chrome.webRequest.onSendHeaders.addListener(
  ({ requestId, method, requestHeaders }) => {
    if (method !== "OPTIONS") pending.set(requestId, requestHeaders);
  },
  CUSTOMER_DATA,
  // Without "extraHeaders" the browser leaves the cookies out.
  ["requestHeaders", "extraHeaders"],
);

chrome.webRequest.onCompleted.addListener(({ requestId, statusCode }) => {
  const headers = pending.get(requestId);
  pending.delete(requestId);
  // An accepted request proves that its headers belong to a working session.
  if (headers && statusCode >= 200 && statusCode < 300) deliver(headers);
}, CUSTOMER_DATA);

chrome.webRequest.onErrorOccurred.addListener(({ requestId }) => {
  pending.delete(requestId);
}, CUSTOMER_DATA);

async function deliver(headers) {
  let reply;
  try {
    reply = await chrome.runtime.sendNativeMessage(NATIVE_HOST, { headers });
  } catch (error) {
    // The browser reports here that `bcol` is missing or failed to start.
    console.warn(error);
    await show("!", "bcol did not answer. Run `bcol extension install` in your terminal.");
    return;
  }
  if (reply?.status === "saved") {
    await show("✓", "bcol received your session. You can go back to your terminal.");
  } else if (reply?.status === "error") {
    await show("!", `bcol could not save the session: ${reply.message}`);
  }
}

async function show(badge, title) {
  await chrome.action.setBadgeText({ text: badge });
  await chrome.action.setTitle({ title });
}
