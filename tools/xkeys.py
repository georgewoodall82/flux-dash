#!/usr/bin/env python3
"""Press keys on an X display, one after another: xkeys.py <display> <key>...

A key of the form click/X/Y clicks the mouse there instead, and keys joined
with + are held down together."""

import ctypes
import sys
import time

x11 = ctypes.CDLL("libX11.so.6")
xtst = ctypes.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x11.XFlush.argtypes = [ctypes.c_void_p]
xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]

display = x11.XOpenDisplay(sys.argv[1].encode())
if not display:
    sys.exit("cannot open the display")
# Without a window manager the keyboard follows the pointer.
xtst.XTestFakeMotionEvent(display, -1, 640, 360, 0)
for key in sys.argv[2:]:
    if key.startswith("click/"):
        _, px, py = key.split("/")
        xtst.XTestFakeMotionEvent(display, -1, int(px), int(py), 0)
        x11.XFlush(display)
        time.sleep(0.3)
        for pressed in (1, 0):
            xtst.XTestFakeButtonEvent(display, 1, pressed, 0)
            x11.XFlush(display)
            time.sleep(0.15)
        time.sleep(0.5)
        continue
    codes = [x11.XKeysymToKeycode(display, x11.XStringToKeysym(one.encode())) for one in key.split("+")]
    for pressed in (1, 0):
        for code in codes:
            xtst.XTestFakeKeyEvent(display, code, pressed, 0)
        x11.XFlush(display)
        time.sleep(0.12 if len(codes) == 1 else 0.4)
    time.sleep(0.5)
