<!-- 0.1.28 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## Your own look

All in Settings > Appearance:

- **Save looks**: theme, colors, fonts, shapes and background picture under one name. Export a look to a file, picture included, and import it on another computer. "Back to how it was" undoes the last switch.
- **Follow the system's light and dark mode**, with a theme of your choice for each.
- **Accent colors that go with your background picture**, one click away.
- **A theme or accent for one project**, to tell its window from the others.
- Round, slightly round or square corners, compact or roomy lists, and colored file icons.
- Line spacing and ligatures for code are in Settings > Editor, line spacing for the terminal in Settings > Terminal.

## Your own layout

- **Zen mode** (F11): only the code, or only the chat in the Agent view, on the whole screen.
- **Left bar and status bar**: right-click to hide what you don't use. Settings > General also changes the order of the left bar.

## Your own chat

- **A color per account**: click its circle on the Accounts page. It shows on replies, chat tabs and the account picker.
- **Bubbles or flat messages**, and how wide the conversation gets in the Agent view: Settings > Chat and agent.

## Fixed

- **Windows: adding an account** could fail with "The request is not supported (os error 50)".
- What a shell prints first, such as fastfetch, uses the full width of the terminal.
- A picture in a wide tab is no longer drawn behind the terminal.

## Good to know

- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- The new things were tried by hand on Linux only. The Windows sign-in fix has not been tried on a real Windows computer yet, so please report it if adding an account still fails.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
