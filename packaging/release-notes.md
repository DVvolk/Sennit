<!-- 0.1.30 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

This release also has everything from 0.1.29, which was never published.

## The chat

- **Unfinished replies survive a crash.** What the agent had written is saved about once a second and is back in the chat at the next start. Up to a second of text, the output of its tool calls, and unfinished text in subagents' own chats are not.
- **Smoother replies.** Text flows in evenly instead of in chunks, the chat follows it until you scroll up, and there is a scroll bar.
- **Your message is there at once**, also while the agent is busy. Until the agent has it, it has a dashed border; a queued one can be sent now, edited or removed.
- **Search in a chat** with Ctrl+F. A chat opened from a search of the chat list opens at what was found.
- **Alt+PageUp and Alt+PageDown** go to your previous and next message. A "New messages" button appears when something comes in while you read further up.

## Do more with a reply

- **Click a path** like `src/main.rs:42` to open the file at that line.
- **Code blocks** can be applied to their file (you see the change first), inserted at the cursor, put in a new file or run in a terminal.
- **Click a tool call** to see the whole command and its output, or the diff. Several calls in a row fold into one line.
- While a reply runs you see the current step, a timer and Claude's to-do list.
- **Select text** to quote it or have it explained. After a reply that changed files there are buttons to run the tests, review and commit.

## Write messages faster

- **`@`** adds files, folders, functions, the selected code, problems, git changes or terminal output. **`/`** lists skills and saved prompts.
- **Ctrl+L** in the editor sends the selected code to the chat. **Fix with AI**, in the right-click menu, writes a message about the problem at the cursor.
- **Up** in an empty box brings back earlier messages. Messages can be saved as prompts, and the box can be made bigger.

## Language servers you can install

- The **Extensions page** lists servers to install for Rust, TypeScript, Python, C++, Go, PHP and more. They give problems, completion, hover text, go to definition and more. Until now Sennit only used servers that were already on your computer, and for many people none worked.
- Looking at the list connects to nothing. Only **Install** and **Update** go online, and **Remove** deletes a server again. Some need Node.js or Go.
- **Click the server's name in the status bar** to see why it does not work.

## Also new

- **Paste in the terminal with Ctrl+V** (Cmd+V on macOS), or choose another key in Settings > Keyboard. Ctrl+Shift+V works again too.
- **OpenAI accounts** show how much of their limits is used: Settings > Usage.
- **PHP**: colors, language servers, formatting with Pint or Mago, and a skill for the agent.
- **Rattle**, early support: colors, AnTT's language server for proofs, and a skill for the agent.

## Good to know

- The new things were tried by hand on Linux only. If something fails on Windows or macOS, please report it.
- The limits of OpenAI accounts have not been tried with a real account yet: please report figures that look wrong.
- On Linux, Node.js set up through nvm may not be found when Sennit is started from the menu. Starting `sennit` from a terminal helps.
- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
