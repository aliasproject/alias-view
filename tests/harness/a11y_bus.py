#!/usr/bin/env python3
"""Stands in for at-spi-bus-launcher on the test's private session bus: says where the
accessibility bus is (another private bus the test started) and that a screen reader is on.
From Alias Notes.

  python3 tests/harness/a11y_bus.py A11Y_BUS_ADDRESS
"""
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

PATH = "/org/a11y/bus"
XML = """
<node>
  <interface name="org.a11y.Bus">
    <method name="GetAddress"><arg type="s" direction="out"/></method>
  </interface>
  <interface name="org.a11y.Status">
    <property name="IsEnabled" type="b" access="read"/>
    <property name="ScreenReaderEnabled" type="b" access="read"/>
  </interface>
</node>
"""
address = sys.argv[1]
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)


def on_call(_conn, _sender, _path, _iface, _method, _params, invocation):
    invocation.return_value(GLib.Variant("(s)", (address,)))


def on_get(_conn, _sender, _path, _iface, _name):
    return GLib.Variant("b", True)


node = Gio.DBusNodeInfo.new_for_xml(XML)
bus.register_object(PATH, node.interfaces[0], on_call, None, None)
bus.register_object(PATH, node.interfaces[1], None, on_get, None)
Gio.bus_own_name_on_connection(bus, "org.a11y.Bus", Gio.BusNameOwnerFlags.NONE, None, None)
GLib.MainLoop().run()
