"""The MCP server, asked with a plain HTTP client."""
import base64
import http.client
import json
import socket
import threading
import typing
import unittest

import sennit_pane
from sennit_pane import _mcp
from sennit_pane._pane import Pane
from sennit_pane._tools import Tool, WrongArgument
from tests.program import ProgramTest

TOKEN = "secret"
META = {
    "io.modelcontextprotocol/protocolVersion": _mcp.MODERN,
    "io.modelcontextprotocol/clientCapabilities": {},
}


def ask(port, method="POST", body=None, path="/mcp", **headers):
    """The status, headers and content of an answer. A header that is None is left out."""
    all = {
        "Authorization": f"Bearer {TOKEN}",
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    all.update({name.replace("_", "-"): value for name, value in headers.items()})
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    connection.putrequest(method, path, skip_host="Host" in all)
    data = body if isinstance(body, bytes) else json.dumps(body).encode() if body else b""
    if data:
        all.setdefault("Content-Length", str(len(data)))
    for name, value in all.items():
        if value is not None:
            connection.putheader(name, value)
    connection.endheaders(data)
    answer = connection.getresponse()
    content = answer.read()
    connection.close()
    if content and answer.headers.get_content_type() == "application/json":
        content = json.loads(content)
    return answer.status, answer.headers, content


def rpc(method, id=1, **params):
    return {"jsonrpc": "2.0", "id": id, "method": method, "params": params}


class Http(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        pane = Pane()
        # Calls run at once: there is no main loop here.
        pane._put = lambda work: work()

        def add(a: int, b: int = 1):
            """Adds."""
            return a + b

        pane.tool(add)
        cls.server = _mcp.start(None, TOKEN, pane._tools, pane._call_tool)
        cls.port = cls.server.server_port
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def modern(self, method, name=None, meta=META, **params):
        headers = {"MCP-Protocol-Version": _mcp.MODERN, "Mcp-Method": method}
        if name is not None:
            headers["Mcp-Name"] = params["name"] = name
        return ask(self.port, body=rpc(method, _meta=meta, **params), **headers)

    def test_only_with_the_token(self):
        body = rpc("ping")
        self.assertEqual(ask(self.port, body=body)[0], 200)
        for token in (None, "", "secret", "Bearer", "Bearer secre", "Bearer secret2", "Bearer \xe9"):
            for method in ("POST", "GET", "OPTIONS"):
                status, headers, _ = ask(self.port, method, body, Authorization=token)
                self.assertEqual(status, 401, token)
                self.assertEqual(headers["WWW-Authenticate"], "Bearer")

    def test_not_for_web_pages(self):
        body, port = rpc("ping"), self.port
        for host in ("evil.example", f"evil.example:{port}", "127.0.0.1", "127.0.0.1:1", ""):
            self.assertEqual(ask(port, body=body, Host=host)[0], 403, host)
        self.assertEqual(ask(port, body=body, Host=f"localhost:{port}")[0], 200)
        for origin in ("https://evil.example", "null", "http://127.0.0.1", f"https://127.0.0.1:{port}"):
            self.assertEqual(ask(port, body=body, Origin=origin)[0], 403, origin)
        self.assertEqual(ask(port, body=body, Origin=f"http://127.0.0.1:{port}")[0], 200)

    def test_listens_on_this_computer_only(self):
        self.assertEqual(self.server.server_address[0], "127.0.0.1")
        with self.assertRaises(OSError):
            with socket.socket() as s:
                s.bind(("127.0.0.1", self.port))
                s.listen()

    def test_a_taken_port_is_not_shared(self):
        second = _mcp.start(self.port, TOKEN, {}, None)
        self.addCleanup(second.server_close)
        self.assertNotEqual(second.server_port, self.port)

    def test_requests_that_are_no_messages(self):
        port = self.port
        for method in ("GET", "DELETE"):
            status, headers, _ = ask(port, method)
            self.assertEqual((status, headers["Allow"]), (405, "POST"))
        self.assertEqual(ask(port, body=rpc("ping"), path="/other")[0], 404)
        self.assertEqual(ask(port, body=rpc("ping"), Content_Type="text/plain")[0], 415)
        self.assertEqual(ask(port)[0], 411)
        self.assertEqual(ask(port, body=b"x", Content_Length="99999999999")[0], 413)
        for body, code in [
            (b"{", -32700),
            (b"[" * 100000, -32700),
            (b"\xff", -32700),
            ([rpc("ping")], -32600),
            ({"id": 1, "method": "ping"}, -32600),
            (rpc("ping", id=None), -32600),
            ({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": [1]}, -32600),
        ]:
            status, _, answer = ask(port, body=body)
            self.assertEqual((status, answer["error"]["code"]), (400, code), body)

    def test_the_protocol_with_a_handshake(self):
        def result(method, **params):
            status, _, answer = ask(self.port, body=rpc(method, **params), **headers)
            self.assertEqual((status, answer["id"]), (200, 1))
            return answer["result"]

        headers = {}
        hello = {"capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}
        for asked, given in [("2025-06-18",) * 2, ("2025-11-25",) * 2, ("2024-11-05", "2025-11-25")]:
            answer = result("initialize", protocolVersion=asked, **hello)
            self.assertEqual(answer["protocolVersion"], given)
            self.assertEqual(answer["capabilities"], {"tools": {}})
        headers["MCP-Protocol-Version"] = "2025-11-25"
        note = {"jsonrpc": "2.0", "method": "notifications/initialized"}
        status, _, content = ask(self.port, body=note, **headers)
        self.assertEqual((status, content), (202, b""))
        self.assertEqual(result("ping"), {})
        self.assertEqual([t["name"] for t in result("tools/list")["tools"]], ["look", "add"])
        answer = result("tools/call", name="add", arguments={"a": 2})
        self.assertEqual(answer, {"content": [{"type": "text", "text": "3"}], "isError": False})
        status, _, answer = ask(self.port, body=rpc("resources/list"), **headers)
        self.assertEqual((status, answer["error"]["code"]), (200, -32601))

    def test_the_protocol_without_one(self):
        status, _, answer = self.modern("server/discover")
        result = answer["result"]
        self.assertEqual((status, result["resultType"]), (200, "complete"))
        self.assertIn(_mcp.MODERN, result["supportedVersions"])
        self.assertIn("io.modelcontextprotocol/serverInfo", result["_meta"])
        result = self.modern("tools/list")[2]["result"]
        self.assertEqual((result["ttlMs"], result["cacheScope"]), (0, "private"))
        result = self.modern("tools/call", "add", arguments={"a": 2, "b": 5})[2]["result"]
        self.assertEqual((result["content"][0]["text"], result["resultType"]), ("7", "complete"))
        status, _, answer = self.modern("ping")
        self.assertEqual((status, answer["error"]["code"]), (404, -32601))

    def test_headers_have_to_match(self):
        body = rpc("tools/call", name="add", arguments={"a": 1}, _meta=META)
        good = {"MCP-Protocol-Version": _mcp.MODERN, "Mcp-Method": "tools/call", "Mcp-Name": "add"}
        self.assertEqual(ask(self.port, body=body, **good)[0], 200)
        encoded = "=?base64?" + base64.b64encode(b"add").decode() + "?="
        self.assertEqual(ask(self.port, body=body, **{**good, "Mcp-Name": encoded})[0], 200)
        for name in good:
            for value in (None, "other", "=?base64?!?="):
                status, _, answer = ask(self.port, body=body, **{**good, name: value})
                self.assertEqual((status, answer["error"]["code"]), (400, -32020), (name, value))
        for meta, code in [
            ({}, -32602),
            ({"io.modelcontextprotocol/protocolVersion": _mcp.MODERN}, -32602),
        ]:
            status, _, answer = self.modern("tools/list", meta=meta)
            self.assertEqual((status, answer["error"]["code"]), (400, code))
        old = {"MCP-Protocol-Version": "1900-01-01"}
        status, _, answer = ask(self.port, body=rpc("tools/list"), **old)
        self.assertEqual((status, answer["error"]["code"]), (400, -32022))
        self.assertIn(_mcp.MODERN, answer["error"]["data"]["supported"])

    def test_wrong_calls(self):
        for name in ("nothing", 5, None):
            answer = ask(self.port, body=rpc("tools/call", name=name))[2]
            self.assertEqual(answer["error"]["code"], -32602)
        for arguments in ({}, {"a": "x"}, {"a": 1.5}, {"a": True}, {"a": 1, "c": 1}):
            result = ask(self.port, body=rpc("tools/call", name="add", arguments=arguments))[2]["result"]
            self.assertTrue(result["isError"], arguments)


class Running(ProgramTest):
    def test_a_slow_tool_streams_and_look_does_not_wait(self):
        app = self.start("""
            import time
            pane.show("Before")
            @pane.tool
            def slow():
                pane.show("Working")
                time.sleep(7)
                return "slept"
            pane.run()
            """)
        app.wait_for("Before")
        body = rpc("tools/call", name="slow", arguments={})
        with socket.create_connection(("127.0.0.1", app.mcp_port), timeout=20) as s:
            data = json.dumps(body).encode()
            head = (
                f"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{app.mcp_port}\r\n"
                f"Authorization: Bearer {app.token}\r\nContent-Type: application/json\r\n"
                f"Accept: application/json, text/event-stream\r\nContent-Length: {len(data)}\r\n\r\n"
            )
            s.sendall(head.encode() + data)
            app.wait_for("Working")
            self.assertEqual(app.call("look").text, "Working")
            answer = b""
            while chunk := s.recv(65536):
                answer += chunk
        head, _, content = answer.partition(b"\r\n\r\n")
        self.assertIn(b"text/event-stream", head)
        self.assertTrue(content.startswith(b": still working\n\n"))
        self.assertIn(b"slept", content)

    def test_what_tools_can_return(self):
        app = self.start("""
            dot = pane.png(1, 1, b"abc")
            @pane.tool
            def give(what: str):
                return {"none": None, "dict": {"a": [1, "ü"]}, "list": [1, 2], "picture": dot,
                        "both": ["text", dot]}[what]
            pane.run()
            """)
        dot = sennit_pane.png(1, 1, b"abc")
        for what, text, pictures in [
            ("none", "Done.", []),
            ("dict", '{"a": [1, "ü"]}', []),
            ("list", "[1, 2]", []),
            ("picture", "", [dot]),
            ("both", "text", [dot]),
        ]:
            self.assertEqual(app.call("give", what=what), (text, pictures, False))
        answer = app.call("give", what="no such")
        self.assertTrue(answer.is_error)
        self.assertIn("KeyError", answer.text)
        self.assertEqual(app.call("look").text, "The pane is empty.")

    def test_the_port_of_last_time_is_used_again(self):
        first = self.start("pane.show('a'); pane.run()")
        first.wait_for("a")
        port = first.mcp_port
        first.close()
        second = self.start("pane.show('b'); pane.run()", mcp_port=port)
        second.wait_for("b")
        self.assertEqual(second.mcp_port, port)


class Schema(unittest.TestCase):
    def test_from_hints_and_docstring(self):
        def tool(
            days: typing.Annotated[int, "how many"],
            part: float = 0.5,
            names: typing.List[str] = (),
            side: typing.Literal["buy", "sell"] = "buy",
            limit: typing.Optional[int] = None,
            anything=None,
        ):
            """Does it.

            At length."""
            return days, part, names, side, limit

        listed = Tool(tool).listed()
        self.assertEqual(listed["description"], "Does it.\n\nAt length.")
        schema = listed["inputSchema"]
        self.assertEqual(schema["required"], ["days"])
        p = schema["properties"]
        self.assertEqual(p["days"], {"type": "integer", "description": "how many"})
        self.assertEqual(p["part"], {"type": "number", "default": 0.5})
        self.assertEqual((p["names"]["type"], p["names"]["items"]), ("array", {"type": "string"}))
        self.assertEqual(p["side"], {"enum": ["buy", "sell"], "default": "buy"})
        self.assertEqual(p["limit"]["anyOf"], [{"type": "integer"}, {"type": "null"}])
        self.assertEqual(p["anything"], {"default": None})

        call = Tool(tool).call
        result = call({"days": 3.0, "part": 2, "names": ["a"], "limit": 4})
        self.assertEqual(repr(result), "(3, 2.0, ['a'], 'buy', 4)")
        for wrong in ({}, {"days": "3"}, {"days": 1, "names": [1]}, {"days": 1, "side": "hold"},
                      {"days": 1, "limit": "x"}, {"days": 1, "more": 1}, {"days": float("inf")}):
            with self.assertRaises(WrongArgument, msg=wrong):
                call(wrong)

    def test_functions_that_cannot_be_tools(self):
        def many(*args):
            pass

        def strange(when: complex):
            pass

        for function in (many, strange):
            with self.assertRaises(TypeError):
                Tool(function)
        with self.assertRaises(ValueError):
            Tool(lambda: None)


if __name__ == "__main__":
    unittest.main()
