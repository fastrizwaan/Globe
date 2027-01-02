#!/bin/sh
# Runs UI scenarios side by side: run.sh <output folder> <steps files...>
here=$(dirname "$(realpath "$0")"); out=$1; shift; port=${PORT_BASE:-8810}; engine_args=$GLOBE_ENGINE_ARGS
for steps; do
  port=$((port + 1)); n=$(basename "$steps" .steps); mkdir -p "$out"
  case $steps in *tight*) export SCREEN=700x760; unset ADW_DEBUG_COLOR_SCHEME;; *phone*) export SCREEN=360x720 ADW_DEBUG_COLOR_SCHEME=prefer-dark;; *narrow*) export SCREEN=420x760 ADW_DEBUG_COLOR_SCHEME=prefer-dark;; *video*|*wide*) export SCREEN=1920x1080; unset ADW_DEBUG_COLOR_SCHEME;; *dark*) unset SCREEN; export ADW_DEBUG_COLOR_SCHEME=prefer-dark;; *) unset SCREEN ADW_DEBUG_COLOR_SCHEME;; esac
  case $steps in *scaled*) export SCALE=1.25;; *) unset SCALE;; esac
  case $steps in *start*) url=;; *theme*) url=http://127.0.0.1:$port/theme.html;; *withdraw*) url=http://127.0.0.1:$port/withdraw.html;; *flick*) url=http://127.0.0.1:$port/flick.html;; *hold*) url=http://127.0.0.1:$port/hold.html;; *spelling*) url=http://127.0.0.1:$port/spelling.html;; *pointer*) url=http://127.0.0.1:$port/pointer.html;; *desktop*) url=http://127.0.0.1:$port/desktop.html;; *media*) url=http://127.0.0.1:$port/media.html;; *slider*) url=http://127.0.0.1:$port/slider.html;; *passkeys*) url=http://localhost:$port/passkeys.html;; *answers*) url=http://127.0.0.1:$port/answers.html;; *select*) url=http://127.0.0.1:$port/select.html;; *video*) url=http://127.0.0.1:$port/video.html;; *) url=http://127.0.0.1:$port/index.html;; esac
  case $steps in *places*|*side_panel*) export GLOBE_ENGINE_ARGS=--load-extension=$here/extension_places;; *extension*) export GLOBE_ENGINE_ARGS=--load-extension=$here/extension;; *) [ -n "$engine_args" ] && export GLOBE_ENGINE_ARGS="$engine_args" || unset GLOBE_ENGINE_ARGS;; esac
  sed "s/PORT/$port/g" "$steps" > "$out/$n.now"
  rm -rf "$out/$n/data"
  # Most scenarios click where the GNOME style has things. STYLE=chrome runs them in the default style, to look at.
  # What they type must not go to a search engine.
  case ${STYLE:-$n} in *edge*) layout=edge;; *firefox*) layout=firefox;; *safari*) layout=safari;; *chrome*|*unique*) layout=chrome;; *) layout=gnome;; esac
  case $n in *wide*) size='"window-width": 900, "window-height": 700, ';; *) size=;; esac # for two windows next to each other
  # The sidebar of tabs, open or as a rail, with everything in it or not.
  case $n in *side_all*) size="$size\"tabs-place\": \"sidebar\", ";; *side_tabs*) size="$size\"tabs-place\": \"side\", ";; esac
  case $n in *rail*) size="$size\"tabs-sidebar-closed\": true, ";; esac
  # The button for the overview is in all of them, so that the others are where the scenarios click.
  mkdir -p "$out/$n/data"; echo "{$size\"layout\": \"$layout\", \"overview-button\": true, \"search-suggestions\": ${SUGGESTIONS:-false}}" > "$out/$n/data/settings.json"
  case $n in *places*|*bookmarks_bar*) sed "s|127.0.0.1/|127.0.0.1:$port/|g" "$here/bookmarks.json" > "$out/$n/data/bookmarks.json";; esac
  case $n in *bar_many*) python3 -c "import json; print(json.dumps([{'url': f'http://127.0.0.1:$port/{n}', 'title': f'Bookmark Number {n}'} for n in range(40)]))" > "$out/$n/data/bookmarks.json"; sed -i 's/{/{"bookmarks-bar": true, /' "$out/$n/data/settings.json";; esac
  (python3 "$here/server.py" $port > "$out/$n.log" & server=$!
   timeout 170 python3 "$here/desktop.py" "$out/$n" "$out/$n.now" $url > "$out/$n.out" 2>&1; kill $server) &
done; wait
for steps; do n=$(basename "$steps" .steps); echo "== $n"; cat "$out/$n.out" "$out/$n.log"; grep -vE 'frame_timings|^$' "$out/$n/app.log" | head -12; done
