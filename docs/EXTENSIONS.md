# Writing extensions

An extension adds to the editor without changing the app: a color **theme**, **snippets**,
**code completion**, and **commands** (in the command picker and the explorer's right-click
menu, with their own **settings** and **keyboard shortcuts**). It is a folder. Anyone can write
one, and the app checks it before installing it.

## Quick start

```sh
cd extensions-sdk
./build-example.sh          # compiles examples/hello to WebAssembly (ext.wasm)
```

In the app: **Extensions** (puzzle icon) -> **From folder...** -> pick `extensions-sdk/examples/hello`.
You see what it contains and what it is allowed to do, then choose **Install**.

To write your own: copy `extensions-sdk/examples/hello`, change `extension.toml`, edit
`src/lib.rs`, rebuild. An extension with only a theme and/or snippets needs no code at all:
leave out the `[wasm]` section.

## Layout

```
my-extension/
  extension.toml          required
  themes/ocean.json       optional, listed in the manifest
  snippets/rust.json      optional, listed in the manifest
  ext.wasm                optional, the compiled code
  README.md, LICENSE      optional, shown/kept
```

Only the manifest, the files it lists, and top-level README / LICENSE / NOTICE are installed.
Everything else in the folder (your Rust source, build files, other docs) is ignored: never
copied and never run. A git repository can therefore hold the source and the built `ext.wasm`.

## extension.toml

```toml
id = "yourname.ocean"          # publisher.name: lowercase letters, digits, hyphens
name = "Ocean"
version = "1.0.0"              # major.minor.patch
author = "Your Name"
license = "MIT"                # optional
description = "A calm blue theme and Rust snippets."   # optional, one line
api = 2                        # the extension API this was written for

[contributes]
themes = [{ name = "Ocean Dark", file = "themes/ocean.json" }]
snippets = [{ language = "rust", file = "snippets/rust.json" }]    # "*" = every language
completions = { languages = ["rust"] }                              # needs [wasm]
commands = [
  # ids must start with your extension id and a dot
  { id = "yourname.ocean.hello", title = "Ocean: say hello", menus = ["palette", "explorer"], when = "ext:rs" },
]
keybindings = [{ command = "yourname.ocean.hello", key = "secondary-shift-h" }]   # api = 2

[[contributes.settings]]                                                          # api = 2
key = "name"
type = "text"
title = "Name"
description = "Who to greet."
default = "world"

[wasm]
module = "ext.wasm"
permissions = ["ui.notify", "completions", "commands"]
```

`when` (explorer menu only): `any` (default), `file`, `dir`, or `ext:<extension>` such as `ext:rs`.

### API versions

| `api` | Adds |
|-------|------|
| 1     | Themes, snippets, completions, commands |
| 2     | `contributes.settings`, `contributes.keybindings`, the host function `setting` |

Version 1 extensions install and run as before; there is no need to change them. Use `api = 2`
only if you need what it adds: versions of Sennit from before it refuse such an extension.

## Settings

Each setting needs `key`, `type`, `title` and `default`; `description` is optional. The user
edits them on the extension's card (**Extensions** -> **Settings**), and they need a `[wasm]`
module that reads them.

| `type`    | `default`          | More |
|-----------|--------------------|------|
| `boolean` | `true` / `false`   | |
| `text`    | one line of text   | at most 1000 characters |
| `number`  | a whole number     | optional `min` and `max` |
| `choice`  | an option's value  | `options = [{ value = "a", label = "First" }, ...]`, 2 to 20 of them |

```toml
[[contributes.settings]]
key = "lines"               # lowercase letters, digits, - and _, at most 40
type = "number"
title = "Stamp lines"
description = "How often the review stamp is repeated."
default = 1
min = 1
max = 5
```

Your code reads the value in effect with `ide::setting("lines")`, or `setting_bool` and
`setting_number`. A change counts from the next call on. A saved value that no longer fits what
your manifest declares (another type, a removed option, a narrower range) counts as not set: you
get the default. You can only read settings your own manifest declares. Values are kept as plain
text in the app's database and are deleted when the user removes the extension: do not ask for
passwords or keys.

## Keyboard shortcuts

`keybindings` suggests one shortcut for a command of your own. Write it in lowercase: `ctrl`,
`alt`, `shift` and `secondary` (Cmd on macOS, Ctrl elsewhere), joined with `-`, then a letter,
digit, symbol, `f1` to `f24`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
`insert`, `delete`, `space` or `enter`. Two steps are separated by a space: `ctrl-k ctrl-h`.
Every step needs `ctrl` or `secondary`, unless it is an F-key or `alt` with a named key.

It is only a suggestion:
- A shortcut the app, its text boxes or the user already use stays theirs, and so does the start
  of a longer one. Between two extensions, the one installed first keeps it. The review screen,
  the extension's card and Settings > Keyboard show who has the keys.
- The user can change, remove or add a shortcut for any extension command in Settings > Keyboard.
- Inside the terminal the keys go to the shell.

A command started by a shortcut gets an empty `arg`.

## Permissions

Code can only do what its manifest lists **and** the user approved when installing. The
review screen shows each one in plain words with its risk level.

| Permission        | Risk   | Allows |
|-------------------|--------|--------|
| `ui.notify`       | low    | Show a short message |
| `completions`     | low    | Offer completions while typing |
| `commands`        | low    | Add commands to the picker and explorer menu |
| `editor.read`     | medium | Read the text and path of the file being edited |
| `editor.edit`     | medium | Insert text into the file being edited |
| `workspace.read`  | medium | Read files inside the open folder |
| `workspace.write` | high   | Create/overwrite files inside the open folder |

Reading its own settings needs no permission, only their declaration in the manifest.

There is **no** permission for the network, running programs, or files outside the open
folder: the sandbox does not offer them. Local folders only (not remote ones) for the
`workspace.*` permissions. `workspace.write` never writes into places other tools run code
from: any path with a `.git`, `.hg`, `.svn`, `.husky`, `.githooks`, `.claude`, `.cursor`,
`.codex`, `.vscode`, `.idea`, `.envrc` or `.gitmodules` part is refused.

## Contribution formats

**Themes** use the app's own theme format. Copy `crates/ui/assets/theme.json` as a starting
point: `{ "name", "themes": [ { "name", "mode": "dark"|"light", "colors": {...}, "highlight": {...}, "terminal": {...} } ] }`.
Terminal colors you leave out come from the built-in theme, and colors the user picked in Settings > Appearance win over yours.
Colors are `#rgb`, `#rrggbb`, `#rrggbbaa`, `white`/`black`/`transparent`, or palette names like
`neutral-950` (optionally `/opacity`). Sizes and shapes belong to the app, not to themes.

**Snippets** use VS Code's JSON format:
`{ "Name": { "prefix": "fn" | ["fn", "func"], "body": "text" | ["line", "line"], "description": "..." } }`.
Tab stops are flattened: `${1:name}` inserts `name`, `$0` disappears (no tab-stop jumping yet).

**Completions and commands** are handled by your WebAssembly module (below).

## The WebAssembly module

Write it in Rust with the SDK (`extensions-sdk/sdk`), or in anything that compiles to a core
WebAssembly module (`wasm32-unknown-unknown`). With the SDK:

```rust
use sennit_ext_sdk::{self as ide, CompletionItem, CompletionRequest};

ide::export_extension!(completions = complete, command = run);

fn complete(req: &CompletionRequest) -> Vec<CompletionItem> {
    if req.prefix.starts_with("he") {
        vec![CompletionItem::new("hello").insert("println!(\"hello\");").kind("snippet")]
    } else { vec![] }
}

fn run(command_id: &str, arg: &str) -> Result<(), String> {
    ide::notify("Hello!");     // needs ui.notify
    Ok(())
}
```

`arg` is the clicked entry's path **relative to the open folder** for the explorer menu (empty
for the folder itself), otherwise empty. Host functions: `log`, `notify`, `doc_text`,
`doc_path`, `insert_text`, `read_file`, `write_file`, `setting`. `insert_text` and `write_file` take effect
after your handler returns, applied by the app.

### Raw interface (no SDK)

Imports, all from the module `ide`, strings are UTF-8 as `(ptr, len)` in your memory:
`log(i32,i32)`, `notify(i32,i32)`, `doc_text(dst,cap)->i32`, `doc_path(dst,cap)->i32`,
`insert_text(i32,i32)->i32`, `read_file(path,len,dst,cap)->i32`, `write_file(path,len,data,len)->i32`,
`setting(key,len,dst,cap)->i32` (API 2). The ones with `dst,cap` return the full length, or a negative
error; `setting` gives `true`/`false`, the number in digits, the text, or the option's `value`, and -1
for a key the manifest does not declare.
Exports: `memory`; `ide_alloc(size)->ptr` (the host copies inputs there); `ide_completions(ptr,len)->i64`
(input JSON `{language,prefix,line_text,line,column,path}`, returns `(ptr<<32)|len` of a JSON array of
`{label, insert_text?, detail?, kind?}`, or 0); `ide_command(id_ptr,id_len,arg_ptr,arg_len)->i32`
(0 = success). Each call runs in a **fresh instance**: keep no state between calls.

## Safety: what is checked

At install (nothing is installed if any of this fails):
- The manifest is valid, ids are well-formed, command ids carry your extension id.
- At most 30 settings and 50 shortcuts, of known types, with titles without control or invisible
  characters and defaults that fit; shortcuts only for your own commands.
- Only the manifest, listed files and README/LICENSE are used; they must be regular files (no
  symlinks), of an allowed type (`toml json md txt wasm`), within size limits (4 MB module,
  1 MB other files, 16 MB total).
- Themes and snippets parse and look sane.
- The module is valid WebAssembly, imports **only** the functions above (no WASI), every
  import is covered by a permission in the manifest (`setting`: by declared settings and `api = 2`),
  it exports `memory` and the handlers it
  declares, and its memory is bounded.
- A SHA-256 of every installed file is recorded; the files are re-checked every time the app
  loads them. Edited or added files disable the extension until it is reinstalled.

At run time: a fuel (instruction) budget per call, a memory cap, output size caps, file access
only inside the open folder (symlinks that leave it are refused), and an extension that fails
five times in a row is switched off.

## Install sources

*From folder* and *From git* (https or ssh URL; the repository must contain one `extension.toml`).
Git installs remember their URL: the **Update** button fetches again and re-runs every check,
highlighting any permission the new version adds. The shortcuts it suggests are listed every time;
what the user chose for its settings and shortcuts stays.

## Not there yet

Hover and go-to-definition, language servers, tab-stop
jumping in snippets, state kept between calls, and remote-folder file access.
