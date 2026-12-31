#!/usr/bin/env python3
"""Counts how often the desktop was asked to tell when to draw a surface, and still has to answer.
It never answers for a surface that shows nothing, but does so all at once when that goes away, and closes the connection if
that is too much for it.

usage: unanswered.py <log of a program that ran with WAYLAND_DEBUG=1>
"""
import collections, re, sys
asked, open_now, most = {}, collections.Counter(), collections.Counter()
for line in open(sys.argv[1], errors='replace'):
    if ask := re.search(r'-> wl_surface[#@](\d+)\.frame\(new id wl_callback[#@](\d+)\)', line):
        surface, callback = ask.groups()
        asked[callback] = surface
        open_now[surface] += 1
        most[surface] = max(most[surface], open_now[surface])
    elif answer := re.search(r'(?<!-> )wl_callback[#@](\d+)\.done', line):
        if surface := asked.pop(answer[1], None):
            open_now[surface] -= 1
worst = max(most.values(), default=0)
print(f'surfaces {len(most)}, unanswered at most {worst}:', 'none pile up' if most and worst < 150 else 'they pile up')
