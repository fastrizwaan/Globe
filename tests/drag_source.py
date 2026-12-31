#!/usr/bin/env python3
"""A small window, from which a file can be dragged. usage: drag_source.py <file>"""
import sys, gi
gi.require_version('Gdk', '4.0')
gi.require_version('Gtk', '4.0')
from gi.repository import Gdk, Gio, GLib, Gtk
Gtk.init()
window = Gtk.Window(decorated=False, default_width=120, default_height=120)
source = Gtk.DragSource(actions=Gdk.DragAction.COPY)
source.connect('prepare', lambda *a: Gdk.ContentProvider.new_for_value(Gdk.FileList.new_from_list([Gio.File.new_for_path(sys.argv[1])])))
label = Gtk.Label(label='Drag'); label.add_controller(source); window.set_child(label); window.present()
GLib.MainLoop().run()
