"""The program's tools for the agent: an MCP server over HTTP, on this computer only.

It speaks the current protocol, in which every request stands for itself, and the ones before it,
which start with `initialize`: https://modelcontextprotocol.io/specification/2026-07-28
"""
import base64
import concurrent.futures
import hmac
import http.server
import json
import os
import socket
import socketserver

VERSION = "0.1.0"
MODERN = "2026-07-28"
LEGACY = ("2025-11-25", "2025-06-18")
PATH = "/mcp"
MAX_REQUEST = 8 * 1024 * 1024
# A tool that takes longer gets its answer as a stream, kept open with a comment now and then.
# Clients give up on a request that stays silent.
SILENT = 5
KEEP_ALIVE = 15
META = "io.modelcontextprotocol/"
ABOUT = "This program fills a pane of the Sennit editor. `look` shows what the user sees there."


class Problem(Exception):
    """A JSON-RPC error."""

    def __init__(self, code, message, status=200, data=None):
        super().__init__(message)
        self.error = {"code": code, "message": message}
        if data is not None:
            self.error["data"] = data
        self.status = status


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    """`tools`: what there is, by name. `call(name, arguments)` returns a future with the result."""

    daemon_threads = True
    # On Windows this would let a second program use the same port.
    allow_reuse_address = os.name != "nt"
    allow_reuse_port = False

    def __init__(self, port, token, tools, call):
        self.token = token.encode()
        self.tools = tools
        self.call = call
        super().__init__(("127.0.0.1", port), Handler)

    def server_bind(self):
        # Not HTTPServer's, which may ask a name server.
        if os.name == "nt":
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def handle_error(self, request, client_address):
        """A client that went away is nothing to report."""


def start(port, token, tools, call):
    """Tries the port it had last time first."""
    try:
        return Server(port or 0, token, tools, call)
    except OSError:
        return Server(0, token, tools, call)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "sennit-pane"
    sys_version = ""

    def log_message(self, *_):
        pass

    def _length(self):
        try:
            return max(int(self.headers.get("Content-Length", "")), 0)
        except ValueError:
            return None

    def _refuse(self, status, text, headers=()):
        # Closing with unread data could lose the answer.
        left = min(self._length() or 0, MAX_REQUEST)
        self.connection.settimeout(1)
        try:
            while left > 0:
                chunk = self.rfile.read1(min(left, 65536))
                if not chunk:
                    break
                left -= len(chunk)
        except OSError:
            pass
        self.close_connection = True
        self._send(status, text.encode(), "text/plain; charset=utf-8", headers)

    def _send(self, status, body=b"", kind="application/json", headers=()):
        self.send_response(status)
        if body:
            self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        for name, value in headers:
            self.send_header(name, value)
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def _one(self, name):
        """A header that may be there only once."""
        values = self.headers.get_all(name) or []
        return values[0].strip() if len(values) == 1 else ""

    def _allowed(self):
        """Keeps out web pages (also those that point a name at this computer) and other
        programs."""
        port = self.server.server_port
        hosts = (f"127.0.0.1:{port}", f"localhost:{port}")
        if self._one("Host").lower() not in hosts:
            self._refuse(403, "Wrong Host.")
        elif "Origin" in self.headers and self._one("Origin").lower() not in (
            f"http://{h}" for h in hosts
        ):
            self._refuse(403, "Wrong Origin.")
        elif not hmac.compare_digest(
            self._one("Authorization").encode("utf-8", "replace"), b"Bearer " + self.server.token
        ):
            self._refuse(401, "Wrong token.", [("WWW-Authenticate", "Bearer")])
        elif self.path.split("?")[0] != PATH:
            self._refuse(404, f"The tools are at {PATH}.")
        else:
            return True
        return False

    def _not_offered(self):
        if self._allowed():
            self._refuse(405, "Only POST.", [("Allow", "POST")])

    do_GET = do_DELETE = do_PUT = do_PATCH = do_HEAD = do_OPTIONS = _not_offered

    def do_POST(self):
        if not self._allowed():
            return
        length = self._length()
        if length is None:
            return self._refuse(411, "Content-Length is missing.")
        if length > MAX_REQUEST:
            return self._refuse(413, "The request is too large.")
        if self.headers.get_content_type() != "application/json":
            return self._refuse(415, "The request has to be JSON.")
        id = None
        try:
            try:
                message = json.loads(self.rfile.read(length))
            except (ValueError, RecursionError):
                raise Problem(-32700, "Not JSON", 400) from None
            if not isinstance(message, dict) or message.get("jsonrpc") != "2.0":
                raise Problem(-32600, "Not a single JSON-RPC message", 400)
            if "method" not in message or "id" not in message:
                # Notifications, and answers to questions this server never asks.
                return self._send(202)
            if isinstance(message["id"], (str, int)) and not isinstance(message["id"], bool):
                id = message["id"]
            params = message.get("params", {})
            if id is None or not isinstance(message["method"], str) or not isinstance(params, dict):
                raise Problem(-32600, "Not a valid request", 400)
            modern = self._check(message["method"], params)
            self._answer(id, message["method"], params, modern)
        except Problem as p:
            answer = {"jsonrpc": "2.0", "error": p.error}
            if id is not None:
                answer["id"] = id
            self._send(p.status, json.dumps(answer).encode())

    def _check(self, method, params):
        """Whether the request is of the current protocol, whose headers repeat the message."""
        version = self.headers.get("MCP-Protocol-Version")
        meta = params.get("_meta")
        meta = meta if isinstance(meta, dict) else {}
        asked = meta.get(META + "protocolVersion")
        supported = [MODERN, *LEGACY]
        if asked is None:
            if method == "initialize" or version is None or version in LEGACY:
                return False
            if version == MODERN:
                raise Problem(-32602, f"_meta has no {META}protocolVersion", 400)
            asked = version
        if version != asked:
            raise Problem(-32020, "MCP-Protocol-Version does not match the message", 400)
        if asked != MODERN:
            data = {"supported": supported, "requested": asked}
            raise Problem(-32022, "Unsupported protocol version", 400, data)
        if not isinstance(meta.get(META + "clientCapabilities"), dict):
            raise Problem(-32602, f"_meta has no {META}clientCapabilities", 400)
        if self.headers.get("Mcp-Method") != method:
            raise Problem(-32020, "Mcp-Method does not match the message", 400)
        if method == "tools/call" and _decoded(self.headers.get("Mcp-Name")) != params.get("name"):
            raise Problem(-32020, "Mcp-Name does not match the message", 400)
        return True

    def _answer(self, id, method, params, modern):
        about = {"name": "sennit-pane", "version": VERSION}
        can = {"capabilities": {"tools": {}}, "instructions": ABOUT}
        fresh = {"ttlMs": 0, "cacheScope": "private"}

        def message(result):
            if modern:
                result = {**result, "resultType": "complete", "_meta": {META + "serverInfo": about}}
            return json.dumps({"jsonrpc": "2.0", "id": id, "result": result}).encode()

        if method == "tools/call":
            return self._call(params, modern, message)
        if method == "tools/list":
            tools = {"tools": [t.listed() for t in list(self.server.tools.values())]}
            result = {**tools, **fresh} if modern else tools
        elif modern and method == "server/discover":
            result = {"supportedVersions": [MODERN, *LEGACY], **can, **fresh}
        elif not modern and method == "initialize":
            asked = params.get("protocolVersion")
            version = asked if asked in LEGACY else LEGACY[0]
            result = {"protocolVersion": version, **can, "serverInfo": about}
        elif not modern and method == "ping":
            result = {}
        else:
            raise Problem(-32601, f"Method not found: {method}", 404 if modern else 200)
        self._send(200, message(result))

    def _call(self, params, modern, message):
        name, arguments = params.get("name"), params.get("arguments")
        if not isinstance(name, str) or name not in self.server.tools:
            raise Problem(-32602, f"Unknown tool: {name}")
        if not isinstance(arguments, (dict, type(None))):
            raise Problem(-32602, "arguments has to be an object")
        result = self.server.call(name, arguments or {})
        stream = "text/event-stream" in self.headers.get("Accept", "")
        try:
            return self._send(200, message(result.result(SILENT if stream else None)))
        except concurrent.futures.TimeoutError:
            pass
        self.close_connection = True
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            while True:
                self.wfile.write(b": still working\n\n")
                try:
                    done = message(result.result(KEEP_ALIVE))
                    break
                except concurrent.futures.TimeoutError:
                    pass
            self.wfile.write(b"event: message\ndata: " + done + b"\n\n")
        except OSError:
            # The client went away. In the current protocol that means: never mind.
            if modern:
                result.cancel()


def _decoded(header):
    if header and header.startswith("=?base64?") and header.endswith("?="):
        try:
            return base64.b64decode(header[9:-2], validate=True).decode()
        except ValueError:
            return None
    return header
