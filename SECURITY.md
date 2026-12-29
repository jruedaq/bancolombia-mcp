# Security

## Reporting a vulnerability

Use [GitHub's private form](https://github.com/jruedaq/bancolombia-mcp/security/advisories/new). Do not open a public issue, and do not include tokens, cookies or real data from your accounts.

Only the latest version receives fixes.

If you think someone used your session or your password, contact the bank first through its official channels.

## What counts as a vulnerability

- The bank's token or cookies leave the browser, or show up in any output, log or file.
- Anyone but the user can query the bank through `bcol`, such as another user of the computer or a website.
- The extension serves `bcol` when nobody ran `bcol login`, or requests anything other than the user's products and transactions.
- The saved password shows up in any output, log or file, or reaches an assistant or any page other than the bank's login page.
- The saved password is used without the user's approval, or again after a login that failed.
- The MCP server reveals a full account number, or allows anything beyond checking accounts.

## What is out of scope

- A computer that is already compromised. While the session is open, a program running as your user can check your accounts through `bcol`, just as it could read your browser's data. It could also change `bcol` or the extension to steal a saved password the next time you approve its use: `bcol` asks for Touch ID, not the keychain.
- Changes or blocks in the bank's website and API.
