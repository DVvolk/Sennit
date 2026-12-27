<!-- 0.1.25 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## New: your own look

**Settings > Appearance** lets you choose every color, put a picture behind the window and pick the fonts. Changes show at once, and you can reset them one by one or all together. The built-in light theme and the "Color theme" setting are gone; you can still make a light look yourself, and themes from extensions still work.

## New in the chat

- **Claude's questions are buttons.** When Claude wants you to choose, click one or more answers, or type your own.
- **Notifications** when a chat is done, fails or needs you while another window is in front. You can turn them off, or add a sound, in Settings.
- **Drafts are kept.** What you were writing stays with its chat until you send it, also after a restart.
- **Rename chats** with the pencil or the right-click menu in the Chats list.
- Very long chats scroll smoothly.
- When Cursor refuses a command, the chat says how to allow it.

## New: see everything the agent changed

- The list of changed files now also has what the agent did with **shell commands**: edits, new, deleted and moved files. You can undo them and check them in Proof view. This needs a folder on this computer with git; files that git ignores are not listed.
- The list is still there after a restart.
- Proof view judges each function in an edit on its own, and you can undo them one by one.
- The Attempts page can show how much of each attempt is proven.

## New in the editor

These use the language servers you have installed.

- **Ctrl+Shift+O** lists what is in the open file, **Ctrl+T** finds a name in the whole project.
- **Ctrl+.** offers quick fixes, and hints show a function's parameters while you type a call.

## New: Source Control and servers

- **Tags, rebase and force push.** Force push asks first and refuses if the remote changed in the meantime.
- **Trash on the server.** Files you delete in a folder on a server can be put back: right-click in the file tree and choose "Trash on the Server…". What the AI deletes itself there does not go to the trash.

## New for extensions (API 2)

Settings, keyboard shortcuts, hover text, Go to definition and snippets with tab stops. Existing extensions keep working. See `docs/EXTENSIONS.md`.

## Fixed

- Shortcuts and the links on the welcome page work right after startup.
- Normal messages from extensions no longer look like errors.
- Settings with many options are a dropdown instead of rows of buttons.

## Good to know

- Versions up to 0.1.12 can't update to this one by themselves: download it here once.
- This was tried by hand on Linux only. Windows and macOS are built and tested automatically, so please report what breaks. macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
