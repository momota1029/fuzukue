"""Give the editor window focus on the isolated Xvfb display."""
import ctypes as c
import os
import sys

if os.environ.get("FUZUKUE_SHOT_XVFB") != "1":
    raise SystemExit("Expected the private capture display")
xlib = c.CDLL("libX11.so.6")
xlib.XOpenDisplay.argtypes = (c.c_char_p,)
xlib.XOpenDisplay.restype = c.c_void_p
xlib.XSetInputFocus.argtypes = (c.c_void_p, c.c_ulong, c.c_int, c.c_ulong)
xlib.XCloseDisplay.argtypes = (c.c_void_p,)
display = xlib.XOpenDisplay(None)
if not display:
    raise SystemExit("Could not open the Xvfb display")
xlib.XSetInputFocus(display, int(sys.argv[1]), 2, 0)
xlib.XCloseDisplay(display)
