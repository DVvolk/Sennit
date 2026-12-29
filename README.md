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
  <img src="docs/screenshots/editor-chat.png" alt="Sennit: a Rust file in the editor, and next to it the AI chat with the change it just made to that file" width="900">
</p>

Sennit is a fast, free code editor with your AI built in. Sign in with the Claude, Cursor or ChatGPT
subscription you already have. **You don't need an API key.**

Work and personal account? Switch whenever you like and carry on in the same chat.

## Why you might like it

- **All your accounts in one place.** Several Claude accounts, Cursor and OpenAI, side by side.
- **You stay in control.** See what the AI changed and undo it with a click. Claude asks before it deletes anything.
- **Plan first, if you like.** Each chat can just answer, write a plan you can change, or get to work.
- **Get a second opinion.** Another of your accounts checks the answer. Or give two the same task and keep the best result.
- **Nothing gets lost.** Every version of a chat stays, and your files can go back to how they were.
- **Know what matters.** Proof view shows which of the AI's changes your tests really check.
- **Just talk.** Speak instead of typing. Your voice never leaves your computer.
- **A real editor.** Code completion, Git, a terminal and work on servers over SSH, in a small native app written in Rust.
- **Make it yours.** Your own colors, fonts and background, plus extensions.

## See it in action

**One account fixes it, another checks the fix.** Its answer goes back to the first one with a click.

<p align="center">
  <img src="docs/screenshots/second-opinion.gif" alt="The Work account fixes a crash, the Personal account gives a second opinion and misses a test, and the Work account adds it" width="900">
</p>

**Plan first, then run it.** Nothing changes until you say so.

<p align="center">
  <img src="docs/screenshots/plan.gif" alt="A chat switched to Plan writes a plan for a small feature; pressing Run plan changes the code and adds a test" width="900">
</p>

**All your accounts, side by side.** Each signs in through its own official tool.

<p align="center">
  <img src="docs/screenshots/accounts.png" alt="The Accounts page with two Claude accounts, a ChatGPT account and Cursor, each in its own color" width="900">
</p>

**Make it yours.** Ten themes, dark and light, and any picture you like behind your code.

<table>
  <tr>
    <td><img src="docs/screenshots/look-plum.jpg" alt="The Plum theme with a sunset behind the code"></td>
    <td><img src="docs/screenshots/look-sand.jpg" alt="The light Sand theme with dunes behind the code"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/look-forest.jpg" alt="The Forest theme with misty trees behind the code"></td>
    <td><img src="docs/screenshots/look-midnight.jpg" alt="The Midnight theme with northern lights behind the code"></td>
  </tr>
</table>

<sub>Recorded in Sennit 0.1.31 with example accounts and scripted replies.</sub>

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
