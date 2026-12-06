#!/usr/bin/env python3
"""Minimal StatusNotifierItem watcher and host for the Linux tray end-to-end check.

Owns org.kde.StatusNotifierWatcher on the session bus (as a desktop panel does), registers
itself as a host, and draws every registered item's IconPixmap and Title in a small Tk window at
the top-left of the display. A left click on an item calls its Activate(x, y), as a panel does.
Needs python3-dbus, python3-gi and python3-tk. Usage: scripts/sni-host.py (runs until killed).
"""
import sys
import tkinter as tk

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"


class Watcher(dbus.service.Object):
    def __init__(self, bus, on_change):
        super().__init__(bus, "/StatusNotifierWatcher")
        self.bus = bus
        self.items = []
        self.on_change = on_change
        bus.add_signal_receiver(self._owner_changed, "NameOwnerChanged", "org.freedesktop.DBus")

    def _owner_changed(self, name, old, new):
        if new:
            return
        gone = [i for i in self.items if i.split("/", 1)[0] == name]
        for item in gone:
            self.items.remove(item)
            self.StatusNotifierItemUnregistered(item)
        if gone:
            self.on_change()

    @dbus.service.method(WATCHER, in_signature="s", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service, sender=None):
        # The spec allows a bus name (item at /StatusNotifierItem) or an object path on the sender.
        if service.startswith("/"):
            item = f"{sender}{service}"
        else:
            item = f"{service}/StatusNotifierItem"
        if item not in self.items:
            self.items.append(item)
            print(f"sni-host: registered {item}", flush=True)
            self.StatusNotifierItemRegistered(item)
            self.on_change()

    @dbus.service.method(WATCHER, in_signature="s")
    def RegisterStatusNotifierHost(self, service):
        pass

    @dbus.service.signal(WATCHER, signature="s")
    def StatusNotifierItemRegistered(self, item):
        pass

    @dbus.service.signal(WATCHER, signature="s")
    def StatusNotifierItemUnregistered(self, item):
        pass

    @dbus.service.signal(WATCHER, signature="")
    def StatusNotifierHostRegistered(self):
        pass

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, prop):
        return self.GetAll(interface)[prop]

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        if interface != WATCHER:
            raise dbus.exceptions.DBusException(f"sni-host: no interface {interface}")
        return {
            "RegisteredStatusNotifierItems": dbus.Array(self.items, signature="s"),
            "IsStatusNotifierHostRegistered": dbus.Boolean(True),
            "ProtocolVersion": dbus.Int32(0),
        }


def photo_from_pixmaps(root, pixmaps, size=24):
    """Tk image from the SNI IconPixmap (ARGB32, network byte order) closest to size."""
    if not pixmaps:
        return None
    w, h, data = min(pixmaps, key=lambda p: abs(int(p[0]) - size))
    w, h, data = int(w), int(h), bytes(data)
    img = tk.PhotoImage(master=root, width=w, height=h)
    rows = []
    for y in range(h):
        row = []
        for x in range(w):
            a, r, g, b = data[4 * (y * w + x) : 4 * (y * w + x) + 4]
            # Blend over the panel's grey so transparent pixels stay visible.
            r, g, b = ((c * a + 0x40 * (255 - a)) // 255 for c in (r, g, b))
            row.append(f"#{r:02x}{g:02x}{b:02x}")
        rows.append("{" + " ".join(row) + "}")
    img.put(" ".join(rows))
    return img


def main():
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    root = tk.Tk()
    root.title("sni-host")
    root.geometry("+0+0")
    root.configure(bg="#404040")
    widgets = []

    def redraw():
        for w in widgets:
            w.destroy()
        widgets.clear()
        for item in watcher.items:
            name, path = item.split("/", 1)
            props = bus.get_object(name, "/" + path).GetAll(ITEM, dbus_interface=dbus.PROPERTIES_IFACE)
            img = photo_from_pixmaps(root, props.get("IconPixmap", []))
            label = tk.Label(root, text=str(props.get("Title", "")), image=img, compound="left",
                             bg="#404040", fg="white", padx=4, pady=4)
            label.image = img
            label.bind("<Button-1>", lambda e, n=name, p=path: activate(n, p, e))
            label.pack(side="left")
            widgets.append(label)
            print(f"sni-host: drew {item} Id={props.get('Id')!s} Title={props.get('Title')!s}", flush=True)

    def activate(name, path, event):
        print(f"sni-host: Activate({event.x_root}, {event.y_root}) on {name}/{path}", flush=True)
        bus.get_object(name, "/" + path).Activate(
            dbus.Int32(event.x_root), dbus.Int32(event.y_root), dbus_interface=ITEM,
            reply_handler=lambda: None, error_handler=lambda e: print(f"sni-host: Activate failed: {e}", flush=True))

    watcher = Watcher(bus, lambda: root.after(0, redraw))
    # Items announce a changed title or icon with NewTitle / NewIcon; draw them again, as a panel does.
    for signal in ("NewTitle", "NewIcon"):
        bus.add_signal_receiver(lambda *_: root.after(0, redraw), signal, ITEM)
    if bus.request_name(WATCHER) != dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER:
        sys.exit("sni-host: org.kde.StatusNotifierWatcher is already owned")
    print("sni-host: watching", flush=True)

    ctx = GLib.MainContext.default()

    def pump():
        while ctx.pending():
            ctx.iteration(False)
        root.after(10, pump)

    pump()
    root.mainloop()


if __name__ == "__main__":
    main()
