#!/usr/bin/env python3
"""Stands in for the keyring of a desktop, in which the engine keeps passkeys. It forgets all of them as it ends."""
from gi.repository import Gio, GLib
SECRET = 'org.freedesktop.Secret.'
XML = '''<node>
<interface name="org.freedesktop.Secret.Service">
  <method name="OpenSession"><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="v" direction="out"/><arg type="o" direction="out"/></method>
  <method name="ReadAlias"><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
  <method name="Unlock"><arg type="ao" direction="in"/><arg type="ao" direction="out"/><arg type="o" direction="out"/></method>
  <method name="GetSecrets"><arg type="ao" direction="in"/><arg type="o" direction="in"/><arg type="a{o(oayays)}" direction="out"/></method>
</interface>
<interface name="org.freedesktop.Secret.Collection">
  <method name="SearchItems"><arg type="a{ss}" direction="in"/><arg type="ao" direction="out"/></method>
  <method name="CreateItem"><arg type="a{sv}" direction="in"/><arg type="(oayays)" direction="in"/><arg type="b" direction="in"/><arg type="o" direction="out"/><arg type="o" direction="out"/></method>
</interface>
<interface name="org.freedesktop.Secret.Item">
  <method name="SetSecret"><arg type="(oayays)" direction="in"/></method>
  <method name="Delete"><arg type="o" direction="out"/></method>
  <property name="Label" type="s" access="read"/><property name="Attributes" type="a{ss}" access="read"/><property name="Locked" type="b" access="read"/>
</interface>
</node>'''
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
node = Gio.DBusNodeInfo.new_for_xml(XML)
root = '/org/freedesktop/secrets'; collection = root + '/collection/login'
items, made = {}, [0] # by their paths: attributes, secret, registration
def matching(wanted): return [path for path, item in items.items() if all(item[0].get(key) == value for key, value in wanted.items())]
def call(connection, sender, path, interface, method, parameters, invocation):
    a = parameters.unpack(); answer = lambda kind, *values: invocation.return_value(GLib.Variant(kind, values) if kind else None)
    print(method, path, flush=True)
    if method == 'OpenSession': return answer('(vo)', GLib.Variant('s', ''), root + '/session/1')
    if method == 'ReadAlias': return answer('(o)', collection)
    if method == 'Unlock': return answer('(aoo)', a[0], '/')
    if method == 'GetSecrets': return answer('(a{o(oayays)})', {item: (a[1], *items[item][1][1:]) for item in a[0] if item in items})
    if method == 'SearchItems': return answer('(ao)', matching(a[0]))
    if method == 'CreateItem':
        attributes = a[0][SECRET + 'Item.Attributes']; same = [item for item in matching(attributes) if items[item][0] == attributes]
        if same: items[same[0]][1] = a[1]; return answer('(oo)', same[0], '/')
        made[0] += 1; item = f'{collection}/{made[0]}'
        items[item] = [attributes, a[1], bus.register_object(item, node.lookup_interface(SECRET + 'Item'), call, read)]
        return answer('(oo)', item, '/')
    if method == 'SetSecret': items[path][1] = a[0]; return answer('')
    if method == 'Delete': bus.unregister_object(items.pop(path)[2]); return answer('(o)', '/')
def read(connection, sender, path, interface, name):
    return {'Label': GLib.Variant('s', 'item'), 'Attributes': GLib.Variant('a{ss}', items[path][0]), 'Locked': GLib.Variant('b', False)}[name]
bus.register_object(root, node.lookup_interface(SECRET + 'Service'), call)
bus.register_object(collection, node.lookup_interface(SECRET + 'Collection'), call)
Gio.bus_own_name_on_connection(bus, 'org.freedesktop.secrets', 0)
GLib.MainLoop().run()
