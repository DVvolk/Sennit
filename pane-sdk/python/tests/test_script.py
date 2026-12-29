"""Programs that are scripts, with `st`."""
import pathlib
import tempfile
import textwrap
import unittest

from sennit_pane import _testlog
from sennit_pane.testing import Sennit


class Script(unittest.TestCase):
    def start(self, code, **files):
        for name in ("folder", "own"):
            scratch = tempfile.TemporaryDirectory()
            self.addCleanup(scratch.cleanup)
            setattr(self, name, pathlib.Path(scratch.name))
        for name, text in files.items():
            (self.folder / f"{name}.py").write_text(textwrap.dedent(text), encoding="utf-8")
        self.main = self.own / "main.py"
        self.main.write_text("from sennit_pane import st\n" + textwrap.dedent(code), encoding="utf-8")
        app = Sennit(self.main, folder=self.folder)
        self.addCleanup(app.close)
        return app

    def test_controls_run_it_again(self):
        app = self.start("""
            a, b = st.columns(2)
            n = a.slider("Days", 1, 10, 3)
            part = b.slider("Part", 0.0, 1.0, 0.5)
            kind = st.selectbox("Kind", ["x", "y"])
            fees = st.checkbox("Fees")
            word = st.text_input("Word", "w")
            pressed = st.button("Go")
            st.session_state.setdefault("runs", 0)
            st.session_state.runs += 1
            st.write(f"{n!r} {part!r} {kind} {fees} {word} {pressed}")
            """)
        app.wait_for("3 0.5 x False w False")
        app.submit("Days", 4.0)
        app.wait_for("4 0.5 x False w False")
        app.submit("Kind", "y")
        app.toggle("Fees")
        app.submit("Word", "ü")
        app.wait_for("4 0.5 y True ü False")
        app.click("Go")
        app.wait_for("4 0.5 y True ü True")
        app.submit("Days", 5.0)
        app.wait_for("5 0.5 y True ü False")

    def test_the_agent_uses_it_and_hears_what_is_new(self):
        app = self.start("""
            n = st.slider("Days", 1, 10, 3)
            st.text("always")
            if st.button("Go"):
                st.text("went")
            chosen = st.dataframe([["a", 1.5], ["b", True]], columns=["Name", "Value"], on_select="rerun")
            st.text(f"n={n} rows={chosen.selection.rows}")
            """)
        self.assertIn("always", app.call("look").text)
        self.assertEqual(app.call("use", values={"Days": 7}).text.splitlines()[-1], "n=7 rows=[]")
        self.assertNotIn("always", app.call("use", values={"Days": 8}).text)
        self.assertIn("went", app.call("use", click="Go").text)
        self.assertIn("rows=[1]", app.call("use", click="table", row=1).text)
        wrong = app.call("use", values={"Day": 1})
        self.assertTrue(wrong.is_error)
        self.assertIn("Days", wrong.text)

    def test_changed_files_run_it_again(self):
        app = self.start(
            """
            import one
            old = st.load("two.py")
            st.watch(["one.py"], "two.py")
            @st.cache_data
            def slow(n):
                return one.VALUE + n
            st.text(f"now {slow(1)} {old.VALUE}")
            """,
            one="VALUE = 1",
            two="VALUE = 5",
        )
        app.wait_for("now 2 5")
        (self.folder / "one.py").write_text("VALUE = 41")
        app.wait_for("now 42 5")
        (self.folder / "one.py").write_text("VALUE = = 4")
        app.wait_for("SyntaxError")
        (self.folder / "one.py").write_text("VALUE = 10")
        app.wait_for("now 11 5")
        self.main.write_text("from sennit_pane import st\nst.text('another script')")
        app.wait_for("another script")
        self.assertFalse(app.outdated)

    def test_mistakes_are_shown(self):
        app = self.start("st.text('before')\nst.sidebaar('x')")
        app.wait_for("the pane has no st.sidebaar")
        self.assertIn("before", app.text())
        self.assertIn("main.py", app.call("look").text)

    def test_a_slow_run_shows_how_far_it_is_and_gives_way(self):
        app = self.start("""
            import time
            n = st.slider("Days", 1, 10, 3)
            for i in range(40):
                time.sleep(0.05)
                st.text(f"part {i} of {n}")
            st.text(f"done {n}")
            """)
        app.wait_for("running")
        app.submit("Days", 4.0)
        app.wait_for("done 4")
        self.assertNotIn("running", app.text())
        app.submit("Days", 5.0)
        app.wait_for(lambda: "running" in app.text() and "part 5 of 5" in app.text() and "part 39 of 4" in app.text())

    def test_tests_of_the_project(self):
        app = self.start(
            """
            row = st.tests("python -m unittest -v", watch=["test_it.py"])
            st.text(f"chosen {row}")
            """,
            test_it="""
            import unittest
            class T(unittest.TestCase):
                def test_good(self): pass
                def test_bad(self): self.assertEqual(1, 2)
                @unittest.skip("later")
                def test_not(self): pass
            """,
        )
        app.wait_for("✗ 1 of 3 failed, 1 not run")
        self.assertEqual(app.find("tests")["rows"][0], ["✗ failed", "test_it.T.test_bad", "1 != 2"])
        app.click("tests", row=0)
        app.wait_for("chosen (False, 'test_it.T.test_bad', '1 != 2')")
        (self.folder / "test_it.py").write_text("import nothing_like_this")
        app.wait_for("ModuleNotFoundError")

    def test_charts(self):
        try:
            import matplotlib  # noqa: F401
        except ImportError:
            self.skipTest("matplotlib is not installed")
        app = self.start("""
            import matplotlib.pyplot as plt
            st.line_chart({"a": [1, 2], "b": [2, 1]}, title="Lines")
            st.bar_chart({"x": 1, "y": 3})
            st.scatter_chart({"t": [1, 2], "v": [3, 4]}, x="t")
            st.hist_chart([1, 2, 2, 3], mark={"yours": 2})
            st.heatmap([[1, -2], [3, None]], ["p", "q"], [5, 6], mark=(0, 1), middle=0)
            st.heatmap([[n * m for n in range(30)] for m in range(30)])
            fig, ax = plt.subplots()
            ax.plot([1, 2])
            st.pyplot(fig)
            n = st.image([st_png, st_png], ["one", "two"], on_select="rerun")
            st.text(f"picture {n}")
            """.replace("st_png", "__import__('sennit_pane').png(1, 1, b'abc')"))
        app.wait_for("picture None", timeout=40)
        self.assertNotIn("✗", app.text())
        self.assertEqual(len(app.pictures), 9)
        answer = app.call("use", click="images", row=1, pictures=True)
        self.assertIn("picture 1", answer.text)


class TestLog(unittest.TestCase):
    def test_many_kinds(self):
        for text, expected in [
            ("test tests::adds ... ok\ntest tests::fails ... FAILED\n---- tests::fails stdout ----\n"
             "thread 'x' panicked at src/lib.rs:3:5:\nleft is 1\n",
             [(True, "tests::adds", ""), (False, "tests::fails", "left is 1")]),
            ("test_a.py::T::test_one PASSED [ 50%]\ntest_a.py::test_two FAILED [100%]\n____ test_two ____\nE   assert 1 == 2\n",
             [(True, "test_a.py::T::test_one", ""), (False, "test_a.py::test_two", "assert 1 == 2")]),
            ("--- PASS: TestA (0.00s)\n--- SKIP: TestB (0.00s)", [(True, "TestA", ""), (None, "TestB", "")]),
            ("ok 1 - reads\nnot ok 2 - writes", [(True, "reads", ""), (False, "writes", "")]),
            (" ✓ reads days (2 ms)\n ✕ writes days", [(True, "reads days", ""), (False, "writes days", "")]),
        ]:
            self.assertEqual(_testlog.read(text), expected)
