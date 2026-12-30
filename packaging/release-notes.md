<!-- 0.1.31 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## Decide what the agent may do

- **Ask, Plan or Edit**, for each chat: the first button below the message box, or Ctrl+Shift+E. Ask only reads and answers. Plan writes a plan first, which you can change before it runs. Edit works as before. Settings has "New chats start in".
- **A second opinion.** The button with two people on a reply asks another of your accounts what it thinks of that reply. It answers in a chat of its own, may read your files but not edit them, and uses that account's limits.
- **A suggested message.** After a reply, the empty message box can show a next message in grey; Tab takes it. Off by default: Settings > Chat and agent > Suggest what to write next. Claude accounts only, and it costs one more small request per reply.

## Nothing gets lost

- **Every version stays.** Editing a message or redoing a reply keeps the old one. `‹ 2/3 ›` below the message switches between them.
- **New chat from any message**, with everything said up to there.
- **Put files back** to how they were before a message or after a reply. You see the differences first, and it can be undone. Works for replies from now on, not for folders on a server.

## See what happens

- **The answer stands apart** from what the agent said while it was working.
- **Code changes in the chat**: the first changed lines in color instead of only the file name. Off by default: Settings > Chat and agent > Show code changes in the chat.
- **What a reply took**: time and tokens next to the name. OpenAI accounts show only the time.
- **How full the agent's memory is**, for Claude. "Summarize and continue in a fresh session" goes on from a summary, so a long chat costs less.

## Find your way

- **Pin, tag and archive chats** with a right-click in the list. **Bookmark** messages, and find them with Ctrl+Shift+B.
- Replies show when they were written, and a line marks each new day.
- **The whole chat from the keyboard**: Ctrl+J reads the messages, and Enter lists what you can do with one. Ctrl+Shift+J goes to a chat, Ctrl+Shift+H searches all chats, Ctrl+Shift+A answers the agent.
- **Arrange the left bar**: drag its buttons, or right-click it for names, sizes and the side it is on. It also counts changed files and chats that wait for you.

## Good to know

- The new things were tried by hand on Linux only, and mostly without a real account. If something does not work as described, please report it.
- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
