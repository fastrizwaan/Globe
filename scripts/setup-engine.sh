#!/bin/sh
# Prepares what the build needs: a copy of the engine from the Ladybird flatpak, its matching source for the headers,
# and the headers that Ladybird's own build would generate.
# usage: setup-engine.sh [--get-engine]   With the option, it downloads the right version of that flatpak if it is missing.
set -e
cd "$(dirname "$(realpath "$0")")/.."
version=2026.52.1
# Of this version in Ladybird's flatpak repository.
commit_x86_64=6c1817b4f2f03de6013a81d6314e40a8aa72ff8781b63734d1fb9a94a4ff9173
commit_aarch64=c51be94468be05a12845cb288a5867e18948ba5f5ed3faea065b28c2ccfe5d66
case $(uname -m) in
  x86_64) commit=$commit_x86_64;;
  aarch64) commit=$commit_aarch64;;
  *) echo "Ladybird has no engine for $(uname -m)." >&2; exit 1;;
esac
# What an earlier run made for another release.
[ "$(cat engine/VERSION 2>/dev/null)" = $version ] || rm -rf engine third_party/ladybird build/gen
# The bridge depends on the exact layout of this release's classes, so no other version will do.
# Others, such as FlatPark, package Ladybird with its files in other places, which does not count.
installed() {
  if [ -d "$(flatpak info --show-location org.ladybird.Ladybird 2>/dev/null)/files/lib" ]; then
    flatpak info org.ladybird.Ladybird | sed -n 's/^ *Version: //p'
  fi
}
if [ ! -d engine/libexec ]; then
  if [ "$1" = --get-engine ] && [ "$(installed)" != $version ]; then
    # In a folder of its own, so that a Ladybird on the system stays as it is.
    export FLATPAK_USER_DIR="$PWD/build/ladybird"
    mkdir -p "$FLATPAK_USER_DIR"
    flatpak remote-add --user --if-not-exists ladybird https://flatpak.ladybird.org/ladybird.flatpakrepo
    flatpak install --user --noninteractive --or-update --no-deps --no-related ladybird org.ladybird.Ladybird
    flatpak update --user --noninteractive --no-deps --no-related --commit=$commit org.ladybird.Ladybird
  fi
  have=$(installed)
  [ "$have" = "$version" ] || { echo "This needs the flatpak org.ladybird.Ladybird from Ladybird's own repository in version $version, but found: ${have:-none}. With --get-engine, it is downloaded." >&2; exit 1; }
  from=$(flatpak info --show-location org.ladybird.Ladybird)/files
  mkdir -p engine
  for part in bin lib libexec share ssl COMMIT; do cp -a "$from/$part" engine/; done
  chmod -R u+w engine
  echo $version > engine/VERSION
  unset FLATPAK_USER_DIR
  rm -rf build/ladybird
fi
if [ ! -x build/venv/bin/patchelf ]; then
  python3 -m venv build/venv && build/venv/bin/pip -q install patchelf
fi
sh scripts/make-relocatable.sh engine build/venv/bin/patchelf
[ -d third_party/ladybird ] || git clone --depth 1 --branch $version https://github.com/LadybirdBrowser/ladybird third_party/ladybird
src=third_party/ladybird out=build/gen
mkdir -p "$out"
[ -x build/tools/bin/cbindgen ] || scripts/sdk.sh 'cargo install -q cbindgen --version 0.29.2 --root build/tools'
python3 scripts/gen-ipc.py $src "$out" & ipc=$!
python3 scripts/gen-headers.py $src "$out" $version & headers=$!
scripts/sdk.sh "sh scripts/gen-url-ffi.sh $src $out"
wait $ipc; wait $headers
python3 scripts/gen-defaults.py "$out/Services/Hub/HubClientEndpoint.h" "$out/HubClientDefaults.h"
echo "Ready. Build with: packaging/flatpak/build.sh"
