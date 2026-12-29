# Security

## Reporting a vulnerability

Use [GitHub's private form](https://github.com/jruedaq/bancolombia-mcp/security/advisories/new). Do not open a public issue, and do not include tokens, cookies or real data from your accounts.

Only the latest version receives fixes.

If you think someone used your session or your password, contact the bank first through its official channels.

## What counts as a vulnerability

- The session, the token or the cookies show up in the output, in the logs, or in a file that other users of the computer can read.
- Session data is sent anywhere other than the bank.
- `bcol` saves a session when nobody ran `bcol login`.
- The MCP server reveals a full account number, or allows anything beyond checking accounts.

## What is out of scope

- A computer that is already compromised. A program running as your user can read the saved session, just as it could read your browser's data.
- Changes or blocks in the bank's website and API.
