#!/bin/sh
# Starts the installed flatpak for a scenario, with the settings that run.sh made for it: check.sh <output folder> tests/flatpak.sh
# The path of the output folder has to be short, for the sockets of the engine.
here=$(dirname "$(realpath "$0")"); data=$GLOBE_DATA_DIR out=$(dirname "$GLOBE_DATA_DIR")
# What Flatpak keeps for the app itself is of this scenario only, too.
export HOME="$out/home"; mkdir -p "$HOME"
# Nothing here shows the dialog for a file that an app in a sandbox asks the desktop for, so this has GTK's own.
case $out in *answers*) gdk=no-portals;; *) gdk=;; esac
unset GLOBE_DATA_DIR XDG_DATA_HOME
exec flatpak run --env=GLOBE_DATA_DIR="$data" ${GTK_IM_MODULE:+--env=GTK_IM_MODULE="$GTK_IM_MODULE"} --env=GDK_DEBUG="$gdk" --filesystem="$out" --filesystem="$here:ro" io.github.fastrizwaan.Globe "$@"
