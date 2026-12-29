#!/usr/bin/env python3
"""Draws the icons of the Edge and Firefox styles, the signs for sound on tabs, and the magnifiers, as filled outlines, since GTK colors nothing else in all versions.

usage: draw-icons.py, which writes to data/icons
"""
import math, os
folder = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'data/icons/hicolor/symbolic/apps')
number = lambda v: f'{v:.2f}'.rstrip('0').rstrip('.')
point = lambda x, y: f'{number(x)} {number(y)}'

def line(x1, y1, x2, y2, w):
    """With round ends."""
    a = math.atan2(y2 - y1, x2 - x1); r = w / 2; dx, dy = -math.sin(a) * r, math.cos(a) * r; q = number(r)
    return f'M{point(x1 - dx, y1 - dy)}L{point(x2 - dx, y2 - dy)}A{q} {q} 0 0 1 {point(x2 + dx, y2 + dy)}L{point(x1 + dx, y1 + dy)}A{q} {q} 0 0 1 {point(x1 - dx, y1 - dy)}z'
def lines(w, *points): return ''.join(line(*a, *b, w) for a, b in zip(points, points[1:]))
def disc(x, y, r, back=False):
    q, s = number(r), int(not back)
    return f'M{point(x - r, y)}A{q} {q} 0 1 {s} {point(x + r, y)}A{q} {q} 0 1 {s} {point(x - r, y)}z'
def ring(x, y, r, w): return disc(x, y, r + w / 2) + disc(x, y, r - w / 2, True)
def arc(x, y, r, w, start, end):
    """Clockwise from one angle to another, in degrees from the right."""
    at = lambda r, a: point(x + r * math.cos(math.radians(a)), y + r * math.sin(math.radians(a))); far = int(end - start > 180); o, i, q = r + w / 2, r - w / 2, number(w / 2)
    return f'M{at(o, start)}A{number(o)} {number(o)} 0 {far} 1 {at(o, end)}A{q} {q} 0 0 1 {at(i, end)}A{number(i)} {number(i)} 0 {far} 0 {at(i, start)}A{q} {q} 0 0 1 {at(o, start)}z'
def frame(x, y, width, height, r, w):
    def one(x, y, width, height, r, back):
        q = number(r); c = [(x + r, y), (x + width - r, y), (x + width, y + r), (x + width, y + height - r), (x + width - r, y + height), (x + r, y + height), (x, y + height - r), (x, y + r)]
        if back: c = [c[0]] + c[:0:-1]; return 'M' + point(*c[0]) + ''.join(('A%s %s 0 0 0 ' % (q, q) if i % 2 == 0 else 'L') + point(*p) for i, p in enumerate(c[1:])) + 'z'
        return 'M' + point(*c[0]) + ''.join(('L' if i % 2 == 0 else 'A%s %s 0 0 1 ' % (q, q)) + point(*p) for i, p in enumerate(c[1:] + c[:1])) + 'z'
    return one(x, y, width, height, r, False) + one(x + w, y + w, width - 2 * w, height - 2 * w, max(r - w, .3), True)
def star(x, y, r, w=None):
    corner = lambda r, i: (x + r * (1 if i % 2 == 0 else .47) * math.sin(math.pi * i / 5), y - r * (1 if i % 2 == 0 else .47) * math.cos(math.pi * i / 5))
    points = [corner(r, i) for i in range(10)]
    if w: return lines(w, *points, points[0])
    return 'M' + 'L'.join(point(*p) for p in points) + 'z' + lines(1, *points, points[0])

def draw(style, w):
    edge = style == 'edge'; icons = {}
    a, b, h = (.7, 15.3, 5.3) if edge else (1.5, 14.5, 5)
    icons['back'] = lines(w, (a, 8), (b, 8)) + lines(w, (a + h, 8 - h), (a, 8), (a + h, 8 + h))
    icons['forward'] = lines(w, (a, 8), (b, 8)) + lines(w, (b - h, 8 - h), (b, 8), (b - h, 8 + h))
    if edge: icons['reload'] = arc(8, 8, 6.5, w, 5, 325) + lines(w, (13.4, 1.4), (13.4, 4.9), (9.9, 4.9))
    else: icons['reload'] = arc(8, 8.2, 5.6, w, 20, 318) + 'M14.4 1.6V7H9z'
    icons['menu'] = ''.join(disc(x, 8, 1.2) for x in (3, 8, 13)) if edge else ''.join(line(2.7, y, 13.3, y, w) for y in (3.5, 8, 12.5))
    icons['star'] = star(8, 8.5, 7.3, w); icons['starred'] = star(8, 8.5, 7)
    icons['new-tab'] = (line(.8, 8, 15.2, 8, w) + line(8, .8, 8, 15.2, w)) if edge else (line(2.5, 8, 13.5, 8, w) + line(8, 2.5, 8, 13.5, w))
    icons['tabs'] = lines(w, (2.6, 5.6), (8, 10.6), (13.4, 5.6)) if edge else (lines(w, (6.5, 13.2), (3.2, 13.2), (1.6, 11.6), (1.6, 4.4), (3.2, 2.8), (11.8, 2.8), (13.4, 4.4), (13.4, 5.2)) + line(7.5, 3.4, 12.8, 3.4, 2) + ring(10.8, 9.6, 2.9, w) + line(13, 11.8, 15.2, 14, w))
    icons['search'] = ring(6.4, 6.4, 5.3 if edge else 4.9, w) + line(10.2, 10.2, 15, 15, w)
    icons['close'] = line(3.5, 3.5, 12.5, 12.5, 1.1) + line(3.5, 12.5, 12.5, 3.5, 1.1)
    if edge:
        # The buttons of a window, as on Windows.
        icons['window-close'] = icons['close']
        icons['window-minimize'] = 'M3 8H13V9H3z'
        icons['window-maximize'] = frame(3, 3, 10, 10, 1.5, 1)
        icons['window-restore'] = frame(3, 5, 8, 8, 1.5, 1) + lines(1, (5.6, 3.5), (11, 3.5), (12.5, 5), (12.5, 10.4))
        icons['website'] = ring(8, 8, 7.2, w) + line(1.2, 5.6, 14.8, 5.6, w) + line(1.2, 10.4, 14.8, 10.4, w) + arc(17.6, 8, 12.8, w, 146, 214) + arc(-1.6, 8, 12.8, w, -34, 34)
        icons['site'] = ring(8, 8, 7.4, w) + line(8, 7.2, 8, 11.6, w) + disc(8, 4.6, .8)
        icons['library'] = lines(w, (8.6, 10.9), (5.8, 9.4 + 1.6), (2.6, 13.4), (3.4, 9), (.8, 6.4), (4.4, 5.9), (6.2, 2.4), (7.8, 5.6)) + line(10, 5.6, 15.4, 5.6, w) + line(10, 8.6, 15.4, 8.6, w) + line(10, 11.6, 15.4, 11.6, w)
    else:
        icons['site'] = lines(w, (8, 1.2), (13.8, 3.4), (13.8, 7.6), (12.6, 11), (10.6, 13.2), (8, 14.8), (5.4, 13.2), (3.4, 11), (2.2, 7.6), (2.2, 3.4), (8, 1.2)) + lines(w, (5.4, 7.8), (7.3, 9.7), (10.7, 6.2))
    return icons
def save(icons):
    for name, path in icons.items():
        open(f'{folder}/{name}.svg', 'w').write(f'<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path fill="#2e3436" d="{path}"/></svg>\n')
for style, w in (('edge', 1), ('firefox', 1.45)):
    icons = draw(style, w)
    # GTK takes these where the text goes from right to left.
    icons = {f'globe-{style}-{name}-symbolic': path for name, path in icons.items()}
    icons |= {f'globe-{style}-{name}-symbolic-rtl': icons[f'globe-{style}-{other}-symbolic'] for name, other in (('back', 'forward'), ('forward', 'back'))}
    save(icons)
# Small and thin, as in Chrome.
speaker = lines(1.1, (2.55, 6.4), (4.9, 6.4), (7.6, 3.7), (7.6, 12.3), (4.9, 9.6), (2.55, 9.6), (2.55, 6.4))
save({
    'globe-zoom-in-symbolic': ring(6.6, 6.6, 5, 1.45) + line(10.4, 10.4, 14.6, 14.6, 1.6) + line(4.4, 6.6, 8.8, 6.6, 1.3) + line(6.6, 4.4, 6.6, 8.8, 1.3),
    'globe-zoom-out-symbolic': ring(6.6, 6.6, 5, 1.45) + line(10.4, 10.4, 14.6, 14.6, 1.6) + line(4.4, 6.6, 8.8, 6.6, 1.3),
    'globe-sound-symbolic': speaker + 'M9.3 5.7A2.6 2.6 0 0 1 9.3 10.3z' + arc(8.6, 8, 4.8, 1.1, -68, 68),
    'globe-muted-symbolic': speaker + line(10, 6.2, 13.6, 9.8, 1.1) + line(10, 9.8, 13.6, 6.2, 1.1),
})
