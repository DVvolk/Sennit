<h1 align="center">Sennit</h1>

<p align="center">
  <b>One editor, all your AI subscriptions, one chat history.</b>
</p>

<p align="center">
  <a href="https://github.com/NotExenis/Sennit/releases/latest"><b>Download</b></a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="https://github.com/NotExenis/Sennit/issues">Report a problem</a>
</p>

<p align="center">
  <img src="docs/screenshots/editor-chat.png" alt="Sennit: the editor with the AI chat open next to the code, continuing one conversation across two accounts" width="900">
</p>

Sennit is a fast, free code editor with your AI built in. Sign in with the Claude, Cursor or ChatGPT
subscription you already have. **You don't need an API key.**

Work and personal account? Switch whenever you like and carry on in the same chat.

## Why you might like it

- **All your accounts in one place.** Several Claude accounts, Cursor and OpenAI, side by side.
- **You stay in control.** See what the AI changed and undo it with a click. Claude asks before it deletes anything.
- **Let them compete.** Give two accounts the same task and keep the best result.
- **Know what matters.** Proof view shows which of the AI's changes your tests really check.
- **Just talk.** Speak instead of typing. Your voice never leaves your computer.
- **A real editor.** Code completion, Git, a terminal and work on servers over SSH, in a small native app written in Rust.
- **Make it yours.** Your own colors, fonts and background, plus extensions.

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Opening a Rust file, asking the chat a question on one account, then continuing the same chat on a second account" width="900">
</p>

## Get started

1. **[Download Sennit](https://github.com/NotExenis/Sennit/releases/latest)**: the `.AppImage` for Linux, the `.exe` for Windows or the `.dmg` for macOS.
2. **Install the AI tool you use**: [Claude Code](https://claude.com/claude-code), [Cursor CLI](https://cursor.com/cli) or [Codex](https://github.com/openai/codex).
3. **Open Sennit, add your account** and say hello.

Windows and macOS warn you the first time, because the app isn't signed yet.
[Here is how to open it](docs/GUIDE.md#install), along with other ways to install.

> **Sennit is young.** It is used every day on Linux. The Windows and macOS versions pass the automatic tests, but
> we haven't run them by hand yet. If you try one, [tell us how it went](https://github.com/NotExenis/Sennit/issues)!

## Private by design

No tracking and no Sennit account. Your chats stay on your computer, and only the AI tools you installed talk to their
own services. Sennit never reads your passwords or login tokens, and never switches accounts by itself.
[More about privacy](docs/GUIDE.md#privacy-and-safety)

## Join in

Ideas, bug reports and code are all welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), or
[build it yourself](docs/GUIDE.md#build-and-run) with `cargo run -p ui`. You can also
[write an extension](docs/EXTENSIONS.md) or see [what's planned](docs/ROADMAP.md).

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. Third-party notices are in [NOTICE](NOTICE).
Not affiliated with Anthropic, Cursor or OpenAI.
