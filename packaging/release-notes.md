<!-- 0.1.29 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## Language servers you can install

Until now Sennit only used language servers that were already on your computer, and for many people none worked.

- The **Extensions page** lists servers to install: rust-analyzer, TypeScript, Pyright, clangd, gopls, HTML/CSS/JSON, Intelephense (PHP), Bash, YAML, Taplo (TOML) and Marksman (Markdown). They give problems, completion, hover text, go to definition and more.
- The list is part of Sennit, so looking at it connects to nothing. Only **Install** and **Update** go online. Servers go into Sennit's own folder, and **Remove** deletes them again.
- Some need Node.js or Go. For Java and C# the page says how to install the server yourself.
- **Click the server's name in the status bar** to open its card. If a server fails, the card says why.
- Fixed: projects with TypeScript 7, and Rust when rustup's rust-analyzer was never really installed.

## Terminal

- **Paste with Ctrl+V** (Cmd+V on macOS), or choose another key in Settings > Keyboard.
- Fixed: Ctrl+Shift+V did nothing, because the Markdown preview took the key. Ctrl+Shift+T opens a new terminal tab again.

## Also new

- **OpenAI accounts** show how much of their limits is used, like Claude accounts: Settings > Usage.
- **PHP**: colors, language servers, formatting with Pint or Mago, and a skill for the agent.
- **Rattle**, early support: colors for `.rt` and `.antt` files, AnTT's language server for proofs, and a skill for the agent.

## Good to know

- The new things were tried by hand on Linux only. If installing a language server fails on Windows or macOS, please report it with the text on its card.
- The limits of OpenAI accounts have not been tried with a real account yet: please report figures that look wrong.
- On Linux, Node.js set up through nvm may not be found when Sennit is started from the menu. Starting `sennit` from a terminal helps.
- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
