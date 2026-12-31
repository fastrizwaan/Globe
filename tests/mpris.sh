#!/bin/sh
# Asks the media controls of the only Globe on the bus: mpris.sh <method of the player>, "name" for their name, or nothing for their state.
name=$(gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus -m org.freedesktop.DBus.ListNames | grep -o "org.mpris.MediaPlayer2.io.github.fastrizwaan.Globe[^']*")
[ -n "$name" ] || { echo 'no media controls'; exit; }
[ "$1" = name ] && { echo "$name"; exit; }
if [ -n "$1" ]; then gdbus call --session -d "$name" -o /org/mpris/MediaPlayer2 -m org.mpris.MediaPlayer2.Player."$1"
else gdbus call --session -d "$name" -o /org/mpris/MediaPlayer2 -m org.freedesktop.DBus.Properties.GetAll org.mpris.MediaPlayer2.Player; fi 2>&1
