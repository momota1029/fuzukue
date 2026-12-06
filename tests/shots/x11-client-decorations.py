"""Advertise client-side frame support on the dedicated Xvfb display."""

import ctypes as c

xlib = c.CDLL("libX11.so.6")
xlib.XOpenDisplay.argtypes = (c.c_char_p,)
xlib.XOpenDisplay.restype = c.c_void_p
xlib.XDefaultRootWindow.argtypes = (c.c_void_p,)
xlib.XDefaultRootWindow.restype = c.c_ulong
xlib.XInternAtom.argtypes = (c.c_void_p, c.c_char_p, c.c_int)
xlib.XInternAtom.restype = c.c_ulong
xlib.XChangeProperty.argtypes = (
    c.c_void_p, c.c_ulong, c.c_ulong, c.c_ulong, c.c_int, c.c_int,
    c.c_void_p, c.c_int,
)
xlib.XCloseDisplay.argtypes = (c.c_void_p,)

display = xlib.XOpenDisplay(None)
if not display:
    raise SystemExit("Could not open the Xvfb display")
root = xlib.XDefaultRootWindow(display)


def set_root_property(name, type_name, values):
    prop = xlib.XInternAtom(display, name, 0)
    kind = xlib.XInternAtom(display, type_name, 0)
    data = (c.c_ulong * len(values))(*values)
    xlib.XChangeProperty(display, root, prop, kind, 32, 0, data, len(values))


set_root_property(b"_NET_WM_CM_OWNER", b"WINDOW", [root])
set_root_property(
    b"_NET_SUPPORTED", b"ATOM", [xlib.XInternAtom(display, b"_GTK_FRAME_EXTENTS", 0)]
)
xlib.XCloseDisplay(display)
