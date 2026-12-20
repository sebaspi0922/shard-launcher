"""Persistent virtual pointer (zwlr_virtual_pointer_v1) for headless sway.

    python3 vpointer.py FIFO WIDTH HEIGHT

Reads commands from FIFO, one per line:
    abs X Y      moves to the absolute position (output pixels, logical)
    press        left button down
    release      left button up
    quit
While the device is alive, the seat has a pointer and clients receive
wl_pointer (without devices, `seat cursor press` reaches nobody).
"""
import os
import sys
import time

sys.path.insert(0, os.environ["F6_PROTO"])
from pywayland.client import Display  # noqa: E402
from f6proto.wlr_virtual_pointer_unstable_v1 import ZwlrVirtualPointerManagerV1  # noqa: E402
from f6proto.wayland import WlSeat  # noqa: E402

BTN_LEFT = 0x110
fifo, W, H = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
d = Display()
d.connect()
reg = d.get_registry()
found = {}


def on_global(r, name, iface, version):
    if iface == "zwlr_virtual_pointer_manager_v1":
        found["mgr"] = r.bind(name, ZwlrVirtualPointerManagerV1, 1)
    elif iface == "wl_seat":
        found["seat"] = r.bind(name, WlSeat, 1)


reg.dispatcher["global"] = on_global
d.roundtrip()
ptr = found["mgr"].create_virtual_pointer(found["seat"])
d.roundtrip()


def now():
    return int(time.monotonic() * 1000) & 0xFFFFFFFF


print("ready", flush=True)
while True:
    with open(fifo) as f:
        for line in f:
            p = line.split()
            if not p:
                continue
            if p[0] == "abs":
                ptr.motion_absolute(now(), min(max(int(p[1]), 0), W - 1), min(max(int(p[2]), 0), H - 1), W, H)
            elif p[0] == "press":
                ptr.button(now(), BTN_LEFT, 1)
            elif p[0] == "release":
                ptr.button(now(), BTN_LEFT, 0)
            elif p[0] == "quit":
                sys.exit(0)
            ptr.frame()
            d.flush()
            d.roundtrip()
