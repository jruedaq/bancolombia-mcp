// Logs in for the customer, if `bcol` has their password, someone just ran
// `bcol login`, and they approve.
//
// It does nothing if the form is not the one it knows, or if someone already
// typed in it. It never takes anything from the page.

const FORM_LIMIT_MS = 30_000;
const BUTTON_LIMIT_MS = 3_000;
const POLL_INTERVAL_MS = 100;

/** Like `querySelectorAll`, but it also looks inside the web components. */
function findAll(selector, root = document) {
  const inside = [root, ...root.querySelectorAll("*")].flatMap(({ shadowRoot }) =>
    shadowRoot ? findAll(selector, shadowRoot) : [],
  );
  return [...root.querySelectorAll(selector), ...inside];
}

/** Returns the empty form of the bank, as long as there is nothing unexpected. */
function findForm() {
  const cards = findAll("bc-card-authentication");
  const parts = [
    findAll("input#username"),
    findAll("input#password"),
    cards.flatMap((card) => findAll("button.bc-button-primary", card)),
  ];
  if (parts.some((found) => found.length !== 1)) return;
  const [username, password, submit] = parts.flat();
  if (username.value || password.value) return;
  return { username, password, submit };
}

/** Writes in a field and lets the page know, as if someone had typed it. */
function fill(field, text) {
  field.focus();
  field.value = text;
  field.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  field.dispatchEvent(new Event("change", { bubbles: true }));
  field.blur();
}

/** Returns what `find` finds, or nothing if it takes too long. */
async function waitFor(find, limit) {
  const deadline = Date.now() + limit;
  while (Date.now() < deadline) {
    const found = find();
    if (found) return found;
    await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS));
  }
}

async function logIn() {
  if (!(await waitFor(findForm, FORM_LIMIT_MS))) return;
  const credentials = await chrome.runtime.sendMessage("login");
  // The page may have changed while the customer approved.
  const form = credentials && findForm();
  if (!form) return;
  fill(form.username, credentials.username);
  fill(form.password, credentials.password);
  // The page only enables it once it is happy with both.
  const isReady = await waitFor(() => !form.submit.disabled, BUTTON_LIMIT_MS);
  if (isReady) form.submit.click();
}

logIn();
