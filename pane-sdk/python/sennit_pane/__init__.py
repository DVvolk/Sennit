"""Write programs that fill a pane of the Sennit editor.

    import sennit_pane as pane

    def greet():
        pane.show(pane.text("Hello!", "title"))

    pane.show(pane.button("Say hello", on_click=greet))
    pane.run()

`print` goes to the program's log. See README.md.
"""
from . import _stdio

_stdio.take()

from ._mcp import VERSION as __version__  # noqa: E402
from ._pane import Pane as _Pane  # noqa: E402
from ._pictures import png  # noqa: E402
from ._widgets import (  # noqa: E402
    button,
    checkbox,
    column,
    divider,
    image,
    input,
    progress,
    row,
    scroll,
    select,
    slider,
    table,
    text,
)

_pane = _Pane()
copy = _pane.copy
data_dir = _pane.data_dir
figure = _pane.figure
folder = _pane.folder
later = _pane.later
lock = _pane.lock
look = _pane.look
offer = _pane.offer
on = _pane.on
open_file = _pane.open_file
picture = _pane.picture
run = _pane.run
send = _pane.send
set = _pane.set
show = _pane.show
theme = _pane.theme
title = _pane.title
tool = _pane.tool
value = _pane.value
