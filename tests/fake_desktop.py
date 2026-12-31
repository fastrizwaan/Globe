#!/usr/bin/env python3
"""Stands in for the parts of a desktop that Globe asks to keep the screen on and where it is. Prints what it is asked."""
from gi.repository import Gio, GLib
XML = '''<node>
<interface name="org.gnome.SessionManager">
  <method name="RegisterClient"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
  <method name="UnregisterClient"><arg type="o" direction="in"/></method>
  <method name="Inhibit"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="u" direction="out"/></method>
  <method name="Uninhibit"><arg type="u" direction="in"/></method>
</interface>
<interface name="org.freedesktop.portal.Location">
  <method name="CreateSession"><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="Start"><arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <signal name="LocationUpdated"><arg type="o"/><arg type="a{sv}"/></signal>
  <property name="version" type="u" access="read"/>
</interface>
<interface name="org.freedesktop.portal.Inhibit">
  <method name="Inhibit"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <property name="version" type="u" access="read"/>
</interface>
<interface name="org.freedesktop.portal.Request"><method name="Close"/></interface>
<interface name="org.freedesktop.portal.Session"><method name="Close"/></interface>
</node>'''
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
say = lambda *a: print(*a, flush=True)
def call(connection, sender, path, interface, method, parameters, invocation):
    a = parameters.unpack(); who = sender[1:].replace('.', '_'); base = '/org/freedesktop/portal/desktop/'
    if method == 'RegisterClient': return invocation.return_value(GLib.Variant('(o)', ('/org/gnome/SessionManager/Client1',)))
    if method == 'Inhibit' and interface.endswith('portal.Inhibit'):
        request = f"{base}request/{who}/{a[2].get('handle_token', 'inhibit')}{a[1]}"; say('portal: inhibit', a[1], a[2].get('reason'))
        bus.register_object(request, node.lookup_interface('org.freedesktop.portal.Request'), call)
        return invocation.return_value(GLib.Variant('(o)', (request,)))
    if method == 'Close' and interface.endswith('Request'): say('portal: uninhibit', path[-1])
    if method == 'Inhibit': say('inhibit', a[3], a[0], a[2]); return invocation.return_value(GLib.Variant('(u)', (7,)))
    if method == 'Uninhibit': say('uninhibit', a[0])
    if method == 'CreateSession':
        session = f"{base}session/{who}/{a[0]['session_handle_token']}"
        bus.register_object(session, node.lookup_interface('org.freedesktop.portal.Session'), call)
        return invocation.return_value(GLib.Variant('(o)', (session,)))
    if method == 'Start':
        request = f"{base}request/{who}/{a[2]['handle_token']}"; say('location wanted')
        invocation.return_value(GLib.Variant('(o)', (request,)))
        bus.emit_signal(sender, request, 'org.freedesktop.portal.Request', 'Response', GLib.Variant('(ua{sv})', (0, {})))
        place = {'Latitude': GLib.Variant('d', 12.5), 'Longitude': GLib.Variant('d', 77.25), 'Accuracy': GLib.Variant('d', 10.0), 'Altitude': GLib.Variant('d', -1.7e308), 'Speed': GLib.Variant('d', -1.0), 'Heading': GLib.Variant('d', -1.0)}
        return bus.emit_signal(sender, base[:-1], 'org.freedesktop.portal.Location', 'LocationUpdated', GLib.Variant('(oa{sv})', (a[0], place)))
    invocation.return_value(None)
node = Gio.DBusNodeInfo.new_for_xml(XML)
bus.register_object('/org/gnome/SessionManager', node.lookup_interface('org.gnome.SessionManager'), call)
bus.register_object('/org/freedesktop/portal/desktop', node.lookup_interface('org.freedesktop.portal.Location'), call, lambda *a: GLib.Variant('u', 1))
bus.register_object('/org/freedesktop/portal/desktop', node.lookup_interface('org.freedesktop.portal.Inhibit'), call, lambda *a: GLib.Variant('u', 3))
for name in ('org.gnome.SessionManager', 'org.freedesktop.portal.Desktop'): Gio.bus_own_name_on_connection(bus, name, 0)
GLib.MainLoop().run()
