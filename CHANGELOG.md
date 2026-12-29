# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [SemVer](https://semver.org).

## [Unreleased]

### Added

- `bcol` command to check accounts, credit cards, investment funds and transactions, with table, JSON and CSV output.
- Local MCP server with the `get_accounts`, `get_transactions` and `session_status` tools.
- Extension for Chrome, Edge, Brave and Chromium that makes the queries from the bank's own tab, after you log in there.
- On macOS, `bcol login` asks for your username and password once and keeps them in the keychain. From then on, the commands log in for you when there is no session, as soon as you approve it with Touch ID or the password of your Mac.
