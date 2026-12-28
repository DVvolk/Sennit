"""The program's side of the messages (`docs/PANES.md`)."""
import base64
import collections
import concurrent.futures
import json
import os
import pathlib
import sys
import threading
import traceback

from . import _mcp, _pictures, _stdio, _widgets
from ._lock import Lock
from ._tools import Tool, WrongArgument

PROTOCOL = 1
MAX_LINE = 1024 * 1024
MAX_PICTURE = 16 * 1024 * 1024
# How long the program may tidy up after `bye`. Sennit ends it after 2 seconds.
GRACE = 1.5
EVENTS = (
    "theme size shown hidden drawn focus pointer wheel key text click toggle changed submit point "
    "hover saved error"
).split()
# Of these only the newest counts, when several wait.
NEWEST = ("hover", "changed", "size", "theme")


class Pane:
    def __init__(self):
        self._hello = None
        self._starting = threading.RLock()
        # Held while sending, and while what is shown changes.
        self._lock = threading.RLock()
        self._queue = collections.deque()
        self._waiting = threading.Condition()
        self._ended = False
        self._handlers = {}
        self._root = None
        self._known = {}
        self._values = {}
        self._pictures = {}
        look = Tool(self.look, read_only=True)
        self._tools = {look.name: look}

    # Starting and ending.

    def _start(self):
        """Says hello to Sennit. Happens with the first thing the program does."""
        if self._hello is not None:
            return
        with self._starting:
            if self._hello is not None:
                return
            pipes = _stdio.pipes()
            if pipes is None:
                raise SystemExit(
                    "This program fills a pane of Sennit, which has to start it. "
                    "To try it without Sennit, use sennit_pane.testing."
                )
            read, self._out = pipes
            lines = _stdio.lines(read)
            try:
                hello = json.loads(next(lines))
            except (StopIteration, ValueError):
                raise SystemExit("Sennit did not say hello.") from None
            ready = {"type": "ready", "protocol": PROTOCOL}
            if hello.get("mcp_token"):
                try:
                    server = _mcp.start(
                        hello.get("mcp_port"), hello["mcp_token"], self._tools, self._call_tool
                    )
                    threading.Thread(target=server.serve_forever, daemon=True).start()
                    ready["mcp_port"] = server.server_port
                except OSError as e:
                    _log(f"The agent gets no tools: {e}")
            self._write(ready)
            self._hello = hello
            threading.Thread(target=self._read, args=(lines,), daemon=True).start()

    def _read(self, lines):
        for line in lines:
            try:
                message = json.loads(line)
                kind = message["type"]
            except (ValueError, KeyError, TypeError):
                _log(f"Not a message: {line[:200]!r}")
                continue
            if kind == "bye":
                break
            self._put(message)
        self._end()

    def _end(self):
        with self._waiting:
            self._ended = True
            self._waiting.notify_all()
        # The program may be busy, and nobody is left to stop it.
        timer = threading.Timer(GRACE, os._exit, (0,))
        timer.daemon = True
        timer.start()

    def run(self):
        """Waits for the user and the agent, and calls the program's functions, one at a time and
        always on this thread. Returns when Sennit ends the program."""
        self._start()
        while True:
            with self._waiting:
                self._waiting.wait_for(lambda: self._queue or self._ended)
                if self._ended:
                    return
                work = self._queue.popleft()
            try:
                work() if callable(work) else self._handle(work)
            except Exception:
                traceback.print_exc()

    def _put(self, work):
        with self._waiting:
            last = self._queue[-1] if self._queue else None
            if (
                isinstance(work, dict)
                and isinstance(last, dict)
                and work["type"] in NEWEST
                and (work["type"], work.get("id")) == (last["type"], last.get("id"))
            ):
                self._queue.pop()
            self._queue.append(work)
            self._waiting.notify_all()

    # Sending.

    def send(self, message, data=b""):
        """Sends any message of the protocol, also those without a function here."""
        self._start()
        self._write(message, data)

    def _write(self, message, data=b""):
        if data:
            message = {**message, "bytes": len(data)}
        line = json.dumps(message, allow_nan=False, separators=(",", ":")).encode() + b"\n"
        # Sennit would stop the program for these.
        if len(line) > MAX_LINE:
            raise ValueError(f"a {message['type']} message can have 1 MB, not {len(line):,} bytes")
        if message["type"] == "image" and len(data) > MAX_PICTURE:
            raise ValueError(f"a picture can have 16 MB, not {len(data):,} bytes")
        with self._lock:
            try:
                _stdio.write_all(self._out, line + data)
            except OSError:
                # Sennit is gone. Reading notices it too, and ends the program.
                pass

    def title(self, title):
        """Renames the pane."""
        self.send({"type": "title", "title": str(title)})

    def show(self, *widgets):
        """Shows these widgets, below each other, instead of what was there."""
        self._start()
        whole = _widgets.column(*widgets)
        if len(whole["children"]) == 1:
            whole = whole["children"][0]
        root, known = _widgets.prepare(whole)
        with self._lock:
            values = {}
            for id, (widget, plain) in known.items():
                field = _widgets.VALUE.get(plain["type"])
                if not field:
                    continue
                first = plain[field]
                before = self._known.get(id)
                if before and before[1]["type"] == plain["type"]:
                    if plain["type"] == "input" or self._values[id][0] == first:
                        plain[field] = self._values[id][1]
                values[id] = (first, plain[field])
            self._write({"type": "view", "root": root})
            self._root, self._known, self._values = root, known, values

    def value(self, id, default=None):
        """What the user has set or typed in the widget with this id."""
        with self._lock:
            if id not in self._values:
                return default
            return self._as_given(id, self._values[id][1])

    def set(self, id, value):
        """Changes a checkbox, slider or select from the program. The text of an input is the
        user's."""
        with self._lock:
            if id not in self._values:
                raise KeyError(f"no checkbox, slider or select has the id {id!r}")
            plain = self._known[id][1]
            if plain["type"] == "input":
                raise ValueError("the text of an input belongs to the user")
            self._changed(id, type(self._values[id][1])(value))
            self._write({"type": "view", "root": self._root})

    def _changed(self, id, value):
        plain = self._known[id][1]
        plain[_widgets.VALUE[plain["type"]]] = value
        self._values[id] = (self._values[id][0], value)

    def _as_given(self, id, value):
        """Whole numbers for a slider that has only those."""
        whole = getattr(self._known[id][0], "whole", False)
        return int(value) if whole and float(value).is_integer() else value

    def picture(self, id, source):
        """The picture for `image(id)`: PNG or JPEG bytes, a matplotlib figure or a Pillow image."""
        data = _pictures.encode(source)
        self._start()
        with self._lock:
            self._write({"type": "image", "id": str(id), "format": _pictures.kind(data)}, data)
            self._pictures[str(id)] = data

    def offer(self, text, image=None):
        """Shows a card with something the user may add to the chat message. `image`: the id of a
        picture to go with it."""
        message = {"type": "offer", "text": str(text)}
        if image is not None:
            if image != "canvas" and image not in self._pictures:
                raise ValueError(f"there is no picture {image!r}")
            message["image"] = image
        self.send(message)

    def open_file(self, path, line=None):
        """Opens a file of the project, at a line counted from 1. Only right after a click."""
        message = {"type": "open_file", "path": os.fspath(path)}
        if line is not None:
            message["line"] = int(line)
        self.send(message)

    def copy(self, text):
        """Puts text on the clipboard. Only right after a click."""
        self.send({"type": "copy", "text": str(text)})

    # What Sennit said.

    def folder(self):
        """The open project, or None."""
        self._start()
        folder = self._hello.get("folder")
        return pathlib.Path(folder) if folder else None

    def data_dir(self):
        """A folder for the program's own files about this project."""
        self._start()
        folder = pathlib.Path(self._hello["data_dir"])
        folder.mkdir(parents=True, exist_ok=True)
        return folder

    def lock(self, timeout=10):
        """For `with`: keeps other copies of the program out of `data_dir` meanwhile."""
        return Lock(self.data_dir() / ".lock", timeout)

    def theme(self):
        """The look of Sennit: `dark`, `colors`, `font` and `font_size`."""
        self._start()
        return self._hello["theme"]

    def on(self, kind):
        """Decorator for a function that gets every message of this kind, as a dict. For what has
        no function of its own: saved files, the theme, and everything about a canvas."""
        if kind not in EVENTS:
            raise ValueError(f"there is no message {kind!r}, only: {', '.join(EVENTS)}")

        def add(function):
            self._handlers.setdefault(kind, []).append(function)
            return function

        return add

    def _handle(self, message):
        kind, id = message["type"], message.get("id")
        if kind == "theme":
            self._hello["theme"] = {k: v for k, v in message.items() if k != "type"}
        elif kind == "error":
            _log(f"Sennit: {message.get('text')}")
        for function in self._handlers.get(kind, ()):
            _guarded(function, message)
        with self._lock:
            if id not in self._known:
                return
            on, call = self._known[id][0].on, None
            if kind == "click":
                call = "click", *([message["row"]] if message.get("row") is not None else [])
            elif kind == "point":
                call = "click", message["x"], message["y"]
            elif kind == "hover":
                call = "hover", *(message.get("at") or (None, None))
            elif kind in ("toggle", "changed", "submit") and id in self._values:
                value = message["on"] if kind == "toggle" else message["value"]
                before = self._values[id][1]
                self._changed(id, value)
                value = self._as_given(id, value)
                call = "submit" if kind == "submit" else "change", value
                if self._known[id][1]["type"] == "select":
                    call = ("change", value) if value != before else None
        if call and call[0] in on:
            on[call[0]](*call[1:])

    # Tools for the agent.

    def tool(self, function):
        """Decorator: the agent may call this function. It reads the docstring to know what it
        does. Type hints say what it takes; Annotated[int, "days"] explains one argument.

        It can return text, a picture, anything that fits in JSON, or a list of texts and pictures."""
        tool = Tool(function)
        self._tools[tool.name] = tool
        return function

    def look(self):
        """Shows what the user sees in the pane: the text of everything, and the pictures."""
        with self._lock:
            if self._root is None:
                return ["The pane is empty."]
            shown = [i for i, (_, w) in self._known.items() if w["type"] == "image"]
            pictures = [self._pictures[i] for i in shown if i in self._pictures]
            return [_widgets.describe(self._root), *pictures]

    def _call_tool(self, name, arguments):
        tool, future = self._tools[name], concurrent.futures.Future()

        def work():
            if future.set_running_or_notify_cancel():
                future.set_result(_result(tool, arguments))

        # Looking works also while the program is busy.
        work() if tool.function == self.look else self._put(work)
        return future


def _guarded(function, *args):
    try:
        function(*args)
    except Exception:
        traceback.print_exc()


def _result(tool, arguments):
    """Calls a tool. What goes wrong is for the agent to read."""
    try:
        return {"content": _content(tool.call(arguments)), "isError": False}
    except WrongArgument as e:
        error = str(e)
    except Exception as e:
        traceback.print_exc()
        error = f"{type(e).__name__}: {e}"
    return {"content": [{"type": "text", "text": error}], "isError": True}


def _content(value):
    if value and isinstance(value, (list, tuple)):
        if any(map(_pictures.is_picture, value)) or all(isinstance(v, str) for v in value):
            return [part for v in value for part in _content(v)]
    if _pictures.is_picture(value):
        data = _pictures.encode(value)
        kind = f"image/{_pictures.kind(data)}"
        return [{"type": "image", "data": base64.b64encode(data).decode(), "mimeType": kind}]
    if value is None:
        value = "Done."
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    return [{"type": "text", "text": text}]


def _log(text):
    print(text, file=sys.stderr, flush=True)
