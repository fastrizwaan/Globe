#!/bin/sh
# Uses a Globe with mouse, keyboard and finger, and checks what its pages tell. It needs what desktop.py does, but no graphics card.
# usage: check.sh <output folder> <program>
here=$(dirname "$(realpath "$0")"); out=$(realpath -m "$1") failed=0
export GLOBE=$(realpath "$2")
mkdir -p "$out/steps"
# A software renderer needs more time at the start.
for name in dialogs input narrow_touch flick_touch flick_scaled_touch flick_pad flick_wheel forget tabs agent_phone shortcuts extension extension_windows slider_chrome media_chrome desktop_chrome pointer_chrome pointer_small_chrome spelling_chrome answers_chrome places side_panel side_panel_incognito passkeys_chrome passkeys_gone_chrome screenshot_chrome datalist engine_gone_wide overview_switch backlog_video; do sed '0,/^wait .*/s//wait 12/' "$here/$name.steps" > "$out/steps/$name.steps"; done
expect() { # <scenario> <line>...
  name=$1; shift
  for line; do
    grep -qE "^$line" "$out/$name.log" "$out/$name.out" -h || { echo "$name: nothing says \"$line\""; failed=1; bad="$bad $name"; }
  done
}
try() {
  "$here/run.sh" "$out" "$@" > /dev/null 2>&1
  for steps; do
    case $(basename "$steps" .steps) in
      dialogs) expect dialogs 'page: alert done' 'page: confirm true' 'page: prompt zed' 'page: select two' 'page: date 2' 'page: signed in' 'the app is still running';;
      input) expect input 'page: input éxe' 'the app is still running';;
      narrow_touch) expect narrow_touch 'page: scrolled true' 'the app is still running';;
      flick_touch) expect flick_touch 'page: moved 400 ' 'page: clicked' 'the app is still running';;
      flick_scaled_touch) expect flick_scaled_touch 'scale 1.25' 'page: moved 400 ' 'the app is still running';;
      flick_pad) expect flick_pad 'page: moved 200 ' 'page: moved [0-9]{4,} ' 'the app is still running';;
      flick_wheel) expect flick_wheel 'page: moved 120 ' 'page: moved [23][0-9]{3} ' 'page: moved -120 ' 'page: moved 1440 ' 'the app is still running';;
      forget) expect forget 'page: been here: true true' 'the app is still running'
        tail -n 1 "$out/forget.log" | grep -q 'false false' || { echo 'forget: incognito did not forget'; failed=1; bad="$bad forget"; };;
      agent_phone) expect agent_phone 'page: mobile: true true same true' 'the app is still running';;
      shortcuts) expect shortcuts 'new-tab = <Control>w <Alt><Super>n' 'the app is still running';;
      extension) expect extension 'page: extension note 1' 'page: extension menu button' 'page: extension menu one' 'page: input typed' 'page: extension allowed history' 'the app is still running';;
      extension_windows) expect extension_windows 'page: activate: m\*\[second\* index\]' 'page: pin: m\*\[index\^ second\*\]' 'page: tear off: m\[index\*\] n\[select\*\] m\*\[second\*\]' 'page: close: m\*\[index\*\]' 'the app is still running';;
      slider_chrome) expect slider_chrome 'page: slid to 100 buttons 0' 'page: menu' 'page: slid to 300 buttons 0' 'page: slid to 200 buttons 0' 'the app is still running';;
      desktop_chrome) expect desktop_chrome 'page: film plays' 'page: film paused' ".*'PlaybackStatus': <'Playing'>" ".*'xesam:title': <'A Song'>" ".*'mpris:artUrl': <'file://" ".*PropertiesChanged.*'PlaybackStatus': <'Paused'>" 'page: audio plays' 'page: audio paused' 'page: next track' 'page: at 12.5 77.25' 'page: files enter Files' 'page: dropped dragged.html: hello' 'page: file opened' 'the app is still running';;
      spelling_chrome) expect spelling_chrome 'page: text: Speling is hard, see example.com/abc or NATO\.$' 'page: text: (Spieling|Spelling|Spewing) is hard, see example.com/abc or NATO\.$' 'the app is still running';;
      answers_chrome) expect answers_chrome 'page: fruit apple' 'page: followed' 'page: read http://127' 'the app is still running';;
      places) expect places 'page: places bookmarks: .*Toolbar\(Second & Page Index Work\(In a Folder Also in a Folder\)\)' 'page: places visited second.html' 'page: places found: second.html 1$' 'page: places closed: second.html true$' 'page: places tabs: index.html second.html$' 'page: places closed after: 0$' 'page: places history: second.html 2, index.html 1$' 'the app is still running'
        grep -q 'places visited select' "$out/places.log" && { echo 'places: an extension heard of an incognito window'; failed=1; bad="$bad places"; };;
      side_panel) expect side_panel 'page: places sidebar opened' 'page: places sidebar typed bird' 'page: places sidebar width 4[0-9]{2}' 'the app is still running';;
      passkeys_chrome) expect passkeys_chrome 'page: create done true' 'page: sign done true' 'page: key NotAllowedError' 'page: field done true' 'the app is still running';;
      side_panel_incognito) expect side_panel_incognito 'the app is still running'
        grep -q 'sidebar opened' "$out/side_panel_incognito.log" && { echo 'side_panel_incognito: a sidebar opened in an incognito window'; failed=1; bad="$bad side_panel_incognito"; };;
      passkeys_gone_chrome) expect passkeys_gone_chrome 'page: field AbortError' 'page: sign done true' 'page: closed' 'the app is still running';;
      screenshot_chrome) expect screenshot_chrome ' +0 +0 +1 +44 +0 +0 +0 +150$' ' +0 +0 +4 +176 +0 +0 +2 +[0-9]+$' ' +0 +0 +4 +176 +0 +0 +14 +[23][0-9]$' 'the app is still running';;
      pointer_chrome) expect pointer_chrome 'page: has the mouse' 'page: moved by 500 -200 at 1 place' 'page: shot with 0' 'page: gave the mouse back' 'the app is still running';;
      pointer_small_chrome) expect pointer_small_chrome 'page: small window$' 'page: small window gone, video plays' 'the app is still running';;
      media_chrome) expect media_chrome 'page: video paused muted loop true controls false speed 1$' 'page: video paused loud loop true controls false' 'page: video paused loud loop true controls true' 'page: video paused loud loop false controls true speed 1$' 'page: video paused loud loop false controls true speed (1\.|2)' 'the app is still running';;
      datalist) expect datalist 'page: typed ap' 'page: typed apricot' 'page: typed banana' 'page: typed bx' 'page: chose 2' 'page: typed number 15' 'the app is still running';;
      engine_gone_wide) expect engine_gone_wide 'the app is still running';;
      overview_switch) expect overview_switch 'page: second window 1 hidden' 'page: first window 1 visible' 'page: first clicked' 'the app is still running'
        grep -q 'first window 2' "$out/overview_switch.log" && { echo 'overview_switch: the overview woke a page that only is small there'; failed=1; bad="$bad overview_switch"; };;
      tabs) expect tabs 'the app exited with 0';;
      backlog_video) expect backlog_video 'surfaces .* none pile up' 'the app is still running';;
    esac
  done
}
# Two at a time, and once more what failed, as a busy computer can miss a step.
bad=
try "$out/steps/dialogs.steps" "$out/steps/input.steps"
try "$out/steps/narrow_touch.steps" "$out/steps/flick_touch.steps"
try "$out/steps/tabs.steps" "$out/steps/flick_scaled_touch.steps"
try "$out/steps/flick_pad.steps" "$out/steps/flick_wheel.steps"
try "$out/steps/forget.steps" "$out/steps/agent_phone.steps"
try "$out/steps/shortcuts.steps" "$out/steps/extension.steps"
try "$out/steps/extension_windows.steps" "$out/steps/slider_chrome.steps"
try "$out/steps/media_chrome.steps" "$out/steps/desktop_chrome.steps"
try "$out/steps/pointer_chrome.steps" "$out/steps/pointer_small_chrome.steps"
try "$out/steps/spelling_chrome.steps" "$out/steps/answers_chrome.steps"
try "$out/steps/places.steps" "$out/steps/side_panel.steps"
try "$out/steps/passkeys_chrome.steps" "$out/steps/screenshot_chrome.steps"
try "$out/steps/side_panel_incognito.steps" "$out/steps/passkeys_gone_chrome.steps"
try "$out/steps/datalist.steps" "$out/steps/engine_gone_wide.steps"
try "$out/steps/overview_switch.steps"
try "$out/steps/backlog_video.steps"
if [ $failed = 1 ]; then
  echo "Once more:$bad"; again=$(printf '%s\n' $bad | sort -u); failed=0
  for name in $again; do try "$out/steps/$name.steps"; done
fi
[ $failed = 0 ] && echo "Globe does what the tests expect."
exit $failed
