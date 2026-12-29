# Roadmap

Working notes on where the project is going. Not a promise.

## Platforms and releases

- **Old name:** `claude-ide`, the name up to 0.1.12, remains only where existing installs need it: their
  data folder, the signing namespace and copies of the release files. Drop the copies once nobody
  updates from 0.1.12.
- **Windows**: CI builds and tests it and releases have an installer, but nobody has reported using the
  app there: run the UI and fix what breaks; ConPTY terminal polish; decide how to ship remote work
  without OpenSSH multiplexing (a persistent `ssh` process speaking a small protocol would fix it).
- **macOS**: CI builds and tests it and releases have a universal dmg, also untried by hand: platform
  shortcuts, `macFUSE`/`sshfs` handling, the in-app update.
- **Code signing**: Windows (a free option for open source is SignPath Foundation; otherwise
  Azure Trusted Signing) and macOS notarization. Until then installers show warnings.
- **Pin CI actions to commit SHAs** (they use version tags now) and add `cargo deny` / dependency review.

## Product

- Computer use and the assistant on screen: run them on macOS and Windows; buttons by
  name on Windows (UI Automation) and macOS; the pointer there; waiting until the screen is still on X11, macOS and Windows (a fixed time now); keeping the bubble out of Claude's screenshots (macOS and Windows can).
- Extension API v2, next steps: language servers, state between calls, a gallery with signatures.
  Snippets: a menu for choices, and lines indented like the line they are inserted at.
- Remote: agent shell commands on the server.
- Panes: use them by hand on Linux (X11, Wayland, AppImage) and macOS. Next steps: a pane in a window of its own, several panes per program,
  tools for Cursor and OpenAI, charts drawn by Sennit, a helper for Rust.

## Known limits

- Changes an agent makes with shell commands are found by comparing the folder before and after a reply. That needs a local git
  folder, and ignored files are left out. What you or another program change outside Sennit during a reply looks the same.
- Cursor allows one login per machine (it keeps it in the system keyring), so one Cursor account.
- By default Claude runs commands without asking; deleting is always asked (optionally also each account's first command on a PC). Cursor and Codex cannot ask for permission during a reply. Claude can, except in the assistant on screen, in a chat started with its own `--settings`, and with an older Claude Code: there the app asks after the reply and then resumes the session.
- Pane programs run with all the user's rights. Sennit asks again when the command changes, but does not notice changes in the program's files. On Linux and macOS a
  program that leaves its process group on purpose is not ended with the app.
- A pane program hears about files that Sennit or the agent's file tools wrote, not about those of shell commands and other programs.
- Release binaries are large (~58 MB) mostly because of tree-sitter grammars and the GPU stack.
