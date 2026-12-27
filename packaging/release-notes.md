<!-- 0.1.26 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## The assistant on your screen is faster

- **It works ahead** while a page or program is still opening, instead of looking again after every step.
- **It repeats what worked.** Ask for the same thing in the same words, and it can do the same steps again without Claude. If the screen looks different, Claude takes over. It never repeats pressing a button that sends, deletes or pays. The steps, with the text it typed, stay on your computer; switch off "Assistant remembers what worked" in Settings to forget them.

On Linux also:

- **It waits only as long as the screen needs.** On Wayland it follows the screen live instead of waiting a fixed time.
- **Buttons by name in more programs**: Chrome, VS Code and others built the same way. They have to be started while the assistant is at work, so let it open them, or restart them once.
- **"Open the calculator"** works without knowing what the program is called.
- Clicking and scrolling on a second monitor works.

## New in the editor

- **Untitled files** (Ctrl+N) and **Save As** (Ctrl+Shift+S), also in a folder on a server.
- **Up to six terminals side by side**: use the split button, or drag a tab onto the terminal.
- **The same file in both halves** of a split editor, each with its own cursor and scroll position.
- **Git blame** in the status bar: who last changed this line, when, and in which commit. Off at first; switch it on in Settings > Editor. For files on this computer.
- The explorer has a cleaner heading: New file, New folder and a menu.

## Also new

- The background picture can be a GIF or an animated WebP. "Play animation" in Settings > Appearance stops it.
- Proof view judges a new file function by function, and its marks turn grey when the code has changed since.

## Gone

- Replies are no longer read aloud, and the setting for it is gone: the voices did not sound good enough. You can still talk to Sennit.

## Fixed

- Problems in the code are up to date again after undo and paste.

## Good to know

- Versions up to 0.1.12 can't update to this one by themselves: download it here once.
- This was tried by hand on Linux with KDE only. Windows and macOS are built and tested automatically, so please report what breaks. macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
