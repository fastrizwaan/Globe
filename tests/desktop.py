#!/usr/bin/env python3
"""Drives Globe on a private headless GNOME display, with real input and screenshots.

usage: desktop.py <output folder> <steps file> [globe arguments...]
Steps, one per line: wait S | move X Y | click X Y [button] | nudge DX DY[*N] | drag X Y X Y | fling X Y X Y steps S | text ... | key accel | scroll N | flick N [rest] | sideways N [rest] [stay] | fingers X,Y*N ... | tap X Y | swipe X Y X Y [rest] | pinch X Y | shot name | size W H | sh command
"""
import os, re, subprocess, sys, time
import gi
gi.require_version('Gst', '1.0'); gi.require_version('Gdk', '4.0')
from gi.repository import Gst, Gio, GLib, Gdk
Gst.init(None)
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out, steps, args = os.path.abspath(sys.argv[1]), open(sys.argv[2]).read().splitlines(), sys.argv[3:]
os.makedirs(out, exist_ok=True)
W, H = map(int, os.environ.get('SCREEN', '1200x800').split('x'))
name_of_steps = os.path.basename(sys.argv[2])
name = f'globe-test-{os.getpid()}'
procs = []
env = dict(os.environ)
def start(cmd, log, **kw):
    p = subprocess.Popen(cmd, stdout=open(f'{out}/{log}', 'w'), stderr=subprocess.STDOUT, env=env, **kw); procs.append(p); return p
try:
    config = f'{out}/bus.conf'
    open(config, 'w').write(f'<busconfig><type>session</type><listen>unix:tmpdir={os.environ["XDG_RUNTIME_DIR"]}</listen><policy context="default">'
        '<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
    daemon = root + '/build/tools/dbus/dbus-daemon'
    bus = subprocess.Popen([daemon if os.path.exists(daemon) else 'dbus-daemon', '--config-file', config, '--nofork', '--print-address=1'], stdout=subprocess.PIPE, text=True,
        env=dict(env, LD_LIBRARY_PATH=root + '/build/tools/dbus')); procs.append(bus)
    env['DBUS_SESSION_BUS_ADDRESS'] = bus.stdout.readline().strip()
    start(['mutter', '--headless', '--wayland', '--no-x11', f'--wayland-display={name}', '--virtual-monitor', f'{W}x{H}'], 'mutter.log')
    conn = Gio.DBusConnection.new_for_address_sync(env['DBUS_SESSION_BUS_ADDRESS'], Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
    def call(dest, path, iface, method, sig=None, *a):
        return conn.call_sync(dest, path, iface, method, GLib.Variant(sig, a) if sig else None, None, 0, 10000, None).unpack()
    RD, SC = 'org.gnome.Mutter.RemoteDesktop', 'org.gnome.Mutter.ScreenCast'
    for _ in range(100):
        try: rd = call(RD, '/org/gnome/Mutter/RemoteDesktop', RD, 'CreateSession')[0]; break
        except GLib.Error: time.sleep(.1)
    scale = float(os.environ.get('SCALE', 1))
    if scale != 1:
        DC = 'org.gnome.Mutter.DisplayConfig'
        serial, monitors, _, _ = call(DC, '/org/gnome/Mutter/DisplayConfig', DC, 'GetCurrentState')
        mode = next(m for m in monitors[0][1] if m[6].get('is-current')); near = min(mode[5], key=lambda s: abs(s - scale))
        call(DC, '/org/gnome/Mutter/DisplayConfig', DC, 'ApplyMonitorsConfig', '(uua(iiduba(ssa{sv}))a{sv})', serial, 1,
            [(0, 0, near, 0, True, [('Meta-0', mode[0], {})])], {}); print('scale', near)
    sid = call(RD, rd, 'org.freedesktop.DBus.Properties', 'Get', '(ss)', RD + '.Session', 'SessionId')[0]
    sc = call(SC, '/org/gnome/Mutter/ScreenCast', SC, 'CreateSession', '(a{sv})', {'remote-desktop-session-id': GLib.Variant('s', sid)})[0]
    stream = call(SC, sc, SC + '.Session', 'RecordMonitor', '(sa{sv})', 'Meta-0', {'cursor-mode': GLib.Variant('u', 1)})[0]
    node = []
    conn.signal_subscribe(SC, SC + '.Stream', 'PipeWireStreamAdded', stream, None, 0, lambda *a: node.append(a[5].unpack()[0]))
    call(RD, rd, RD + '.Session', 'Start')
    ctx = GLib.MainContext.default()
    end = time.time() + 5
    while not node and time.time() < end: ctx.iteration(False); time.sleep(.02)
    pipe = Gst.parse_launch(f'pipewiresrc path={node[0]} always-copy=true keepalive-time=200 ! videoconvert ! video/x-raw,format=RGB ! appsink name=sink max-buffers=1 drop=true sync=false')
    sink = pipe.get_by_name('sink'); pipe.set_state(Gst.State.PLAYING)
    env.update(WAYLAND_DISPLAY=name, GDK_BACKEND='wayland', GSETTINGS_BACKEND='memory', GTK_A11Y='none')
    env.pop('DISPLAY', None)
    if 'input' in name_of_steps: env['GTK_IM_MODULE'] = 'gtk-im-context-simple' # composes by itself, as there is no IBus here
    if 'keyboard' in name_of_steps or 'backlog' in name_of_steps: env['WAYLAND_DEBUG'] = '1' # tells in app.log what the desktop is asked for
    # Downloads of the test must not end up in the user's folder.
    os.makedirs(out + '/config', exist_ok=True); os.makedirs(out + '/downloads', exist_ok=True)
    open(out + '/config/user-dirs.dirs', 'w').write(f'XDG_DOWNLOAD_DIR="{out}/downloads"\n'); env['XDG_CONFIG_HOME'] = out + '/config'
    env['XDG_DATA_HOME'] = out + ('/data' if 'unique' in name_of_steps else '/xdg')
    if 'unique' not in name_of_steps: env.setdefault('GLOBE_DATA_DIR', out + '/data')
    if 'passkeys' in name_of_steps: start([sys.executable, root + '/tests/fake_keyring.py'], 'keyring.log'); time.sleep(.5)
    if 'desktop' in name_of_steps: start([sys.executable, root + '/tests/fake_desktop.py'], 'fake.log'); time.sleep(.5)
    binary = os.environ.get('GLOBE', root + '/target/debug/globe')
    app = start([binary, *args], 'app.log')
    def rdcall(m, sig, *a): call(RD, rd, RD + '.Session', m, sig, *a)
    def key(sym, down): rdcall('NotifyKeyboardKeysym', '(ub)', sym, down); time.sleep(.012)
    def shot(n):
        s = None; end = time.time() + 1.2
        while time.time() < end:
            s = sink.emit('try-pull-sample', 150 * Gst.MSECOND) or s
        if not s: s = sink.get_property('last-sample')
        if not s: print('no frame for', n); return
        c = s.get_caps().get_structure(0); w, h = c.get_value('width'), c.get_value('height')
        ok, m = s.get_buffer().map(Gst.MapFlags.READ)
        t = Gdk.MemoryTexture.new(w, h, Gdk.MemoryFormat.R8G8B8, GLib.Bytes.new(m.data), m.size // h)
        t.save_to_png(f'{out}/{n}.png')
    key(0xffe1, True); key(0xffe1, False) # mutter drops the first key while it sets up the keyboard
    if 'touch' in name_of_steps: # and the first finger, too
        rdcall('NotifyTouchDown', '(sudd)', stream, 0, 1., 1.); rdcall('NotifyTouchUp', '(u)', 0)
    for x in (5., 9.): rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, x, 5.); time.sleep(.1)
    mods = {'ctrl': 0xffe3, 'shift': 0xffe1, 'alt': 0xffe9, 'super': 0xffeb}
    for line in steps:
        cmd, _, rest = line.partition(' ')
        if not cmd or cmd.startswith('#'): continue
        if app.poll() is not None and cmd not in ('sh', 'wait', 'start'): print('the app exited with', app.returncode, 'before:', line); break
        if cmd == 'wait': time.sleep(float(rest))
        elif cmd in ('move', 'click'):
            p = rest.split(); rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, float(p[0]) * scale, float(p[1]) * scale); time.sleep(.08)
            if cmd == 'click':
                b = int(p[2], 0) if len(p) > 2 else 0x110
                rdcall('NotifyPointerButton', '(ib)', b, True); time.sleep(.05); rdcall('NotifyPointerButton', '(ib)', b, False); time.sleep(.1)
        elif cmd == 'nudge': # the mouse, by some way: 10 -5*20
            p = rest.replace('*', ' ').split() + [1]
            for i in range(int(p[2])): rdcall('NotifyPointerMotionRelative', '(dd)', float(p[0]), float(p[1])); time.sleep(.016)
        elif cmd == 'flick': # two fingers on a touchpad, which go some way in 8 steps, and may rest before they leave it
            p = [float(v) for v in rest.split()] + [0]
            for i in range(8): rdcall('NotifyPointerAxis', '(ddu)', 0., p[0] / 8, 4); time.sleep(.012)
            time.sleep(p[1]); rdcall('NotifyPointerAxis', '(ddu)', 0., 0., 5)
        elif cmd == 'sideways': # two fingers on a touchpad, which go some way in 16 steps, and stay for a while
            p = [float(v) for v in rest.split() if v != 'stay'] + [0]
            for i in range(16): rdcall('NotifyPointerAxis', '(ddu)', p[0] / 16, 0., 4); time.sleep(.016)
            if len(p) > 2: time.sleep(p[1])
            if rest.endswith('stay'): continue
            rdcall('NotifyPointerAxis', '(ddu)', 0., 0., 5)
        elif cmd == 'fingers': # two fingers on a touchpad, step by step: 3,1 0,20*15
            for part in rest.split():
                way, _, times = part.partition('*'); dx, dy = (float(v) for v in way.split(','))
                for i in range(int(times or 1)): rdcall('NotifyPointerAxis', '(ddu)', dx, dy, 4); time.sleep(.016)
            rdcall('NotifyPointerAxis', '(ddu)', 0., 0., 5)
        elif cmd == 'drag': # with the left button, from one place to another
            x1, y1, x2, y2 = (float(v) * scale for v in rest.split())
            rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, x1, y1); time.sleep(.1); rdcall('NotifyPointerButton', '(ib)', 0x110, True)
            for i in range(1, 61): rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, x1 + (x2 - x1) * i / 60, y1 + (y2 - y1) * i / 60); time.sleep(.016)
            rdcall('NotifyPointerButton', '(ib)', 0x110, False); time.sleep(.1)
        elif cmd == 'fling': # a drag of so many steps with a pause after each, which can be over before the app knows
            x1, y1, x2, y2, n, pause = (float(v) for v in rest.split()); n = int(n)
            rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, x1 * scale, y1 * scale); time.sleep(.3); rdcall('NotifyPointerButton', '(ib)', 0x110, True); time.sleep(.05)
            for i in range(1, n + 1): rdcall('NotifyPointerMotionAbsolute', '(sdd)', stream, (x1 + (x2 - x1) * i / n) * scale, (y1 + (y2 - y1) * i / n) * scale); time.sleep(pause)
            rdcall('NotifyPointerButton', '(ib)', 0x110, False); time.sleep(.1)
        elif cmd in ('tap', 'swipe'): # a finger, which goes from one place to another in a swipe
            x1, y1, x2, y2 = [float(v) * scale for v in (rest.split() * 2)[:4]]
            rdcall('NotifyTouchDown', '(sudd)', stream, 0, x1, y1); time.sleep(.06)
            for i in range(1, 21) if cmd == 'swipe' else ():
                rdcall('NotifyTouchMotion', '(sudd)', stream, 0, x1 + (x2 - x1) * i / 20, y1 + (y2 - y1) * i / 20); time.sleep(.016)
            if len(rest.split()) == 5: time.sleep(float(rest.split()[4])) # before the finger is lifted
            rdcall('NotifyTouchUp', '(u)', 0); time.sleep(.1)
        elif cmd == 'hold': # a finger, which rests on a place for some seconds, and may go to another one before it leaves
            p = [float(v) for v in rest.split()]; x, y = p[0] * scale, p[1] * scale
            rdcall('NotifyTouchDown', '(sudd)', stream, 0, x, y); time.sleep(p[2])
            for i in range(1, 21) if len(p) > 3 else ():
                rdcall('NotifyTouchMotion', '(sudd)', stream, 0, x + (p[3] * scale - x) * i / 20, y + (p[4] * scale - y) * i / 20); time.sleep(.016)
            rdcall('NotifyTouchUp', '(u)', 0); time.sleep(.1)
        elif cmd == 'pinch': # two fingers, which go apart from a place
            x, y = (float(v) * scale for v in rest.split())
            for i in range(21):
                for slot, side in ((0, -1), (1, 1)): rdcall('NotifyTouchDown' if i == 0 else 'NotifyTouchMotion', '(sudd)', stream, slot, x, y + side * (60 + 6 * i))
                time.sleep(.016)
            for slot in (0, 1): rdcall('NotifyTouchUp', '(u)', slot)
            time.sleep(.1)
        elif cmd == 'scroll': rdcall('NotifyPointerAxisDiscrete', '(ui)', 0, int(rest)); time.sleep(.1)
        elif cmd == 'text':
            for ch in rest: s = Gdk.unicode_to_keyval(ord(ch)); key(s, True); key(s, False)
        elif cmd == 'key':
            *m, k = rest.split('+'); s = Gdk.keyval_from_name(k)
            for x in m: key(mods[x], True)
            key(s, True); key(s, False)
            for x in reversed(m): key(mods[x], False)
        elif cmd == 'start': # another run, with the arguments given
            app.wait(10); app = start([binary, *rest.split()], 'app2.log')
        elif cmd == 'run': # a second process next to the first
            p = start([binary, *rest.split()], 'second.log')
            try: print('second process exited with', p.wait(6))
            except subprocess.TimeoutExpired: print('second process is still running')
        elif cmd == 'shot': shot(rest)
        elif cmd == 'sh': print(f'$ {rest}\n' + subprocess.run(rest, shell=True, capture_output=True, text=True, env=dict(env, OUT=out, TESTS=root + '/tests')).stdout.rstrip())
        else: print('unknown step', line)
    if app.poll() is None: print('the app is still running'); app.terminate()
    else: print('the app exited with', app.returncode)
    pipe.set_state(Gst.State.NULL)
finally:
    time.sleep(.5)
    for p in reversed(procs):
        if p.poll() is None: p.terminate()
