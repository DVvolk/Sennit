<!-- 0.1.27 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## On Windows: download this one by hand, once

Updating from inside Sennit was broken on Windows: it deleted the installer right before "Run installer" could start it ("The system cannot find the file specified"). That is fixed here, but the version you have now still has the problem. Download the `.exe` below and run it; your accounts, chats and settings stay. After that, updates from Settings > About should work.

## New

- **Ten themes**, dark and light, in Settings > Appearance. Colors you chose yourself stay on top of the theme.
- **Code colors apart from the theme**: eight sets of colors for code only, which go with any theme.

## Fixed

- Updating from inside Sennit on Windows, see above.
- A long error under "Check for updates" no longer runs off the screen.

## Good to know

- Versions up to 0.1.12 can't update to this one by themselves on any system: download it here once.
- The Windows fix is covered by automatic tests, but has not been tried on a real Windows computer yet. Please report it if updating to a later version still fails.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
