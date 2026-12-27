# Changelog

## 0.6.0

### Security

- The web console listens on `127.0.0.1` instead of all interfaces and requires an access token. Before, any device on the network, and any website open in your browser, could add rules to your agent or delete sessions.
- `sync-md` writes only Markdown files that resolve inside the project. Before, it could append to any project file, including shell hooks.
- The console sends a Content-Security-Policy and loads no third-party fonts.

### Added

- `reflector console [--port N] [--project DIR]` starts the console for your project. Before, it always showed the plugin's own directory.
- A Hook Activity view listing what Reflector actually told the agent.

### Removed

- The seeded demo session, "Reset Demo", scripted playbooks, the hook composer, sample-text buttons and manual session creation. The demo session was written into your real state directory and became the CLI's default session.

### Fixed

- The thrash breaker counted failures separated by successful calls on Claude Code.
- The stale-edit guard ignored files re-read through the shell, so on Codex it kept warning, or with `preflight block` kept denying. It now denies once per failed edit.
- A second `sync-md` removed the rules added by the first.
- `analytics` included sessions from other projects.
- CLI commands run from another directory changed the session's recorded project.
