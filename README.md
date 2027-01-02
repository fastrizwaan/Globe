<p align="center"><img src="data/icons/hicolor/256x256/apps/io.github.fastrizwaan.Globe.png" width="160" alt=""></p>

# Globe

A web browser for GNOME, on the engine of [Ladybird](https://ladybird.org).

- **The engine is Ladybird's own**, as that project builds it, and unchanged in how it works.
- **The interface is Globe's own.** It is written from scratch in Rust with GNOME's toolkits, GTK 4 and libadwaita. Its
  styles follow Chrome, Edge, Firefox, Safari and GNOME Web, but it contains none of their code or icons.

Globe was called GoBird before version 0.3.0. The two are separate apps, so Globe starts without the bookmarks, history and
tabs of GoBird.

Globe is an independent project, not made or endorsed by the Ladybird Browser Initiative or GNOME.

## Features

- **Tabs that shrink**, down to their icon, so that more than 33 fit in a window of normal size
- **A preview of the page** when you point at a tab
- **A list of all tabs** with a search, and the tabs you closed last (Ctrl+Shift+A). There is also an overview with
  pictures of the pages (Ctrl+Shift+O). Preferences, Show View All Tabs Button adds a button for it, which the styles
  of GNOME and Safari have anyway
- **An address bar that says what Enter does**: it is the first suggestion, which is highlighted. Below it are your open tabs, bookmarks,
  history, and suggestions of the search engine. For these, what you type is sent to it, but not in incognito windows, and
  not for addresses. Preferences, Search Suggestions turns them off
- **Dark websites**: in the dark style, Globe also darkens websites that only have a light one. Preferences can turn it off
- A start page with your bookmarks as pictures of their pages, and the websites that you visit most. Search the bookmarks, drag them
  into order, and choose the columns, rows, sizes, the space on both sides and a background image. Or have any website for new tabs
- **Five styles**: tabs, sizes and colors like those of Chrome, which is the default, of Edge, of Firefox or of Safari, or the
  style of GNOME. Choose in Preferences, Application Style
- **Tabs on the side**, in all styles: right-click a tab and choose “Show Tabs Vertically”, or Preferences, Tabs. The sidebar can also
  have everything, with the address and the buttons. F9 or its button closes it to a rail of icons, which expands while you point at
  it. Right-click the button to turn that off
- **Shortcuts that you can change**, in the preferences or in a text file that you can copy to another computer
- **Extensions** made for Firefox (experimental), such as uBlock Origin, with their buttons, popups, sidebars, menus and
  shortcuts
- A blocker for ads and trackers, which you can turn on in the preferences. It does not stop the ads in YouTube videos,
  but uBlock Origin does
- Videos in small windows of their own (Picture in Picture), media keys, gamepads, spell checking, and files that you drag onto pages
- Passkeys, which your keyring keeps behind a PIN. Those of a phone work as well, over Bluetooth. Security
  keys are not tested yet, and the Flatpak needs `flatpak override --user --device=all io.github.fastrizwaan.Globe` for them
- Screenshots of a part of a page, of what you see or of all of it, with Ctrl+Shift+S
- Mobile websites on phones
- A star at the end of the address for the bookmark of the page and its folder, and a magnifier for its zoom level, except in the
  style of GNOME
- Incognito windows, bookmarks in a sidebar or in a bar (Ctrl+Shift+B), history, and session restore. Ctrl+Shift+T opens closed tabs and whole windows
  again, also after a restart, and the list of tabs has them all
- Downloads, with a list of the finished ones that stays after a restart
- DNS over HTTPS from the first start, with a choice of providers
- Bars at the bottom in narrow windows

Ctrl+L or Alt+D goes to the address bar, and Ctrl+D bookmarks the page.

The engine is young. Expect pages that look wrong or do not work, and keep another browser for what matters.

### Firefox Themes

Globe can wear a theme that was made for Firefox. Choose “Get Themes” in the preferences, open a theme on
[addons.mozilla.org](https://addons.mozilla.org/firefox/themes/), click “Download file” there, and then “Install”.
Themes show in the styles of Chrome, Edge and Firefox. The styles of GNOME and Safari, narrow windows and incognito windows keep their own colors.
Pictures that move stand still, and themes that need `userChrome.css` or change while you browse do not work.

### Extensions

**Extensions are experimental.** They are made for Firefox. Many work, and some do not.

These were tested in Globe, and work:

| Extension | What it does |
| --- | --- |
| uBlock Origin | Blocks ads and trackers |
| Privacy Badger | Blocks trackers |
| ClearURLs | Removes tracking from addresses |
| I still don't care about cookies | Hides questions about cookies |
| Dark Reader | Makes light websites dark |
| Stylus | Changes the look of websites with your own styles |
| Violentmonkey | Runs your own scripts on websites |
| Vimium | Follows links and scrolls with the keyboard |
| SingleFile | Saves a page as one file |
| SponsorBlock | Skips sponsors in YouTube videos |
| Return YouTube Dislike | Shows the dislikes on YouTube |

The first page that opens when Globe starts can be too early for ClearURLs, Privacy Badger and Vimium. Reload it if they did
nothing there. uBlock Origin Lite and Decentraleyes do not work yet. Globe says so when you install one that is not tested.

If another one fails, check that it works in Firefox, and then
[report it with this form](https://github.com/fastrizwaan/Globe/issues/new?template=extension.yml). Globe can fix its buttons,
popups, menus and installation. The rest is the work of the engine, so such reports are collected for Ladybird.

“Extensions → Get Extensions” in the main menu opens [addons.mozilla.org](https://addons.mozilla.org). Open an extension
there, choose “Download file” below the big button, and then “Install” in the message that appears. “Manage Extensions”
lists what is installed, and also installs files.
An extension runs in incognito windows only if you allow it there.

uBlock Origin also stops the ads in YouTube videos. Give it a few
minutes after the installation to update its lists. Until then, YouTube may still show ads.

With your permission, extensions can read your bookmarks, your history and the tabs that you closed, but nothing of incognito windows.
Globe installs extensions that Mozilla signed. For others, turn on “Allow unsigned extensions” in the engine's own
settings.

## Screenshots

### The Chrome style

![A website in the Chrome style, dark](screenshots/chrome-dark.png)

| 28 open tabs, with the preview of one | The start page, with bookmarks |
| --- | --- |
| ![28 open tabs in the Chrome style, dark](screenshots/chrome-dark-tabs.png) | ![The start page in the Chrome style, dark](screenshots/chrome-dark-new-tab.png) |
| **The panel of a website** | **The list of tabs** |
| ![The panel of a website in the Chrome style, dark](screenshots/chrome-dark-website.png) | ![The list of tabs in the Chrome style, dark](screenshots/chrome-dark-tab-list.png) |
| **A website, light** | **The start page, light** |
| ![A website in the Chrome style, light](screenshots/chrome-light.png) | ![The start page in the Chrome style, light](screenshots/chrome-light-new-tab.png) |

### The Edge, Firefox and Safari styles

| Edge, dark | Firefox, dark |
| --- | --- |
| ![A website in the Edge style, dark](screenshots/edge-dark.png) | ![A website in the Firefox style, dark](screenshots/firefox-dark.png) |
| **Edge, light** | **Firefox, light** |
| ![A website in the Edge style, light](screenshots/edge-light.png) | ![A website in the Firefox style, light](screenshots/firefox-light.png) |
| **Safari, dark** | **Safari, light** |
| ![A website in the Safari style, dark](screenshots/safari-dark.png) | ![A website in the Safari style, light](screenshots/safari-light.png) |

### The GNOME style

![28 open tabs in the GNOME style, dark, with the preview of one](screenshots/dark.png)

| The start page, with bookmarks | The list of tabs |
| --- | --- |
| ![The start page in the GNOME style, dark](screenshots/dark-new-tab.png) | ![The list of tabs in the GNOME style, dark](screenshots/dark-tab-list.png) |
| **A website, light** | **28 open tabs, light** |
| ![A website in the GNOME style, light](screenshots/page.png) | ![28 open tabs in the GNOME style, light](screenshots/tabs.png) |
| **The start page, light** | **The overview of all tabs** |
| ![The start page in the GNOME style, light](screenshots/new-tab.png) | ![The overview of all tabs](screenshots/overview.png) |

### Tabs on the side

| The Chrome style | The rail of the GNOME style, while you point at it |
| --- | --- |
| ![Tabs on the side in the Chrome style, light](screenshots/side-chrome-light.png) | ![The rail of tabs in the GNOME style, dark, expanded over the page](screenshots/side-gnome-dark.png) |
| **Everything in the sidebar, the Safari style** | **Everything in the sidebar, the Edge style** |
| ![The address, buttons and tabs in the sidebar in the Safari style, light](screenshots/side-safari-light.png) | ![The address, buttons and tabs in the sidebar in the Edge style, dark](screenshots/side-edge-dark.png) |

### Preferences

![Preferences, with the style at the top](screenshots/preferences.png)

## Install

Both packages are on the [releases page](https://github.com/fastrizwaan/Globe/releases): `x86_64` for 64-bit Intel and AMD
processors, and `aarch64` for 64-bit ARM.

**Flatpak**, which gets the GNOME 51 runtime from Flathub if you do not have it:

    ./install.sh Globe-*.flatpak                # or: flatpak install --user ./Globe-*.flatpak
    flatpak run io.github.fastrizwaan.Globe

**AppImage**, for systems with glibc 2.39 or newer, such as Ubuntu 24.04 and Fedora 40:

    chmod +x Globe-*.AppImage
    ./Globe-*.AppImage

Neither updates the engine by itself. Its fixes, security fixes included, only arrive with a new version of Globe.

## Benchmarks

Globe next to other browsers, on a laptop with an Intel Core i5-1035G4 and 8 GB of memory. Lower is better. CPU is
in percent of one core.

| One long article | Memory | CPU, idle | CPU, scrolling |
| --- | --- | --- | --- |
| **Globe** | 307 MB | 0.02% | 29% |
| Ladybird 2026.52.0 | 320 MB | 0.03% | 27% |
| GNOME Web 51.3 | 275 MB | 0.03% | 47% |
| Chrome 159 | 559 MB | 0.04% | 34% |
| Firefox 162 | 724 MB | 0.39% | 32% |

| | Memory, 10 tabs | Memory, 720p video | CPU, 720p video | Dropped frames |
| --- | --- | --- | --- | --- |
| **Globe** | 708 MB | 308 MB | 41% | 0 |
| Ladybird 2026.52.0 | 784 MB | 341 MB | 47% | 0 |
| GNOME Web 51.3 | 687 MB | – | – | – |
| Chrome 159 | 668 MB | 555 MB | 18% | 7–11% |
| Firefox 162 | 923 MB | 749 MB | 31% | about 1% |

Globe needs little memory for a few pages, and next to no CPU when nothing happens. With many tabs, Chrome and GNOME Web
need less memory, and Chrome and Firefox play video with less CPU.

These are averages of two to four runs on 27 December 2026, on Fedora 45. The pages were made for the test and came from
the same computer, so real websites will give other numbers. Each browser ran alone on an invisible 1280×800 display, with
a profile that had been used once. Globe was version 0.2.1, then called GoBird, except for the 10 tabs: those are with the change of 0.2.2
that makes them take less memory, and with a new profile. Memory is that of all processes of a browser (PSS), and may not include all memory of
the GPU. Idle is the median after the browser had settled, which took Firefox about a minute. Chrome ran without the
updates of its components. GNOME Web did not play the video in this setup.

## Build

To build Globe and install it as a flatpak in one go, run `./install.sh`. The first time, it downloads a few gigabytes
for the SDK and the engine. After a `git pull`, run it again to update. `./install.sh --uninstall` removes Globe, and
keeps your bookmarks, history and settings.

The single steps:

This needs flatpak, flatpak-builder, Python and git. The compilers come from the GNOME SDK:

    flatpak install flathub org.gnome.Platform//51 org.gnome.Sdk//51 \
      org.freedesktop.Sdk.Extension.llvm22//26.08 org.freedesktop.Sdk.Extension.rust-stable//26.08

    scripts/setup-engine.sh --get-engine         # once: gets the engine and its source, generates headers
    packaging/flatpak/build.sh --install         # builds the flatpak and installs it for you
    packaging/flatpak/build.sh --bundle          # makes build/Globe-<processor>.flatpak
    packaging/appimage/build.sh                  # makes build/Globe-<processor>.AppImage

The flatpak is described in `packaging/flatpak/io.github.fastrizwaan.Globe.yml`, which `flatpak-builder` can also be used
with directly, once `scripts/setup-engine.sh` has run.

Without `--get-engine`, it uses the `org.ladybird.Ladybird` 2026.53.2 that you have installed.

For work on the code, `scripts/sdk.sh 'cargo build'` makes `target/debug/globe`. It runs directly on a system with
GTK 4.18 and libadwaita 1.8 or newer.

GitHub builds both packages for every push (`.github/workflows/packages.yml`). A tag such as `v0.1.0` also publishes
a release with them, and with the tarball that [FlatPark](https://flatpark.org) installs. The files of a release are never
replaced, since FlatPark has their checksums: a fix gets a new version.

## How it works

Ladybird runs as a set of processes: a hub, and others for pages, the network and graphics. Its Qt interface is one more
process that talks to the hub. Globe takes the place of that interface:

    src/ (Rust, GTK) -> bridge/ (C++, a small C interface) -> ladybird-hub and the rest of the engine

The engine is not compiled here. It is taken as it is from the Ladybird flatpak, and the bridge is compiled against the
matching source. That makes Globe quick to build, but ties it to **Ladybird 2026.53.2**. A newer engine needs a new
version and commit in `scripts/setup-engine.sh`, and a bridge that fits its messages.

### New versions of Ladybird

GitHub looks for one every six hours (`.github/workflows/engine-update.yml`), builds Globe with it, and tests the result with
mouse, keyboard and finger (`tests/check.sh`).

- **A bugfix release**, such as 2026.1.1 after 2026.1.0, is published by itself, as the next bugfix version of Globe.
- **A bigger release**, such as 2026.2.0, waits for a person. A pull request has the packages to try, and says how to
  publish them. If *Settings → Actions → General* does not allow GitHub Actions to create pull requests, it is an issue.
- A bugfix release waits as well if `main` has changes that are not published yet, or if the messages between the engine
  and Globe changed, as `bridge/` may have to follow.
- If the build or a test fails, there is an issue, and nothing is published.

To do the same by hand:

    scripts/update-engine.sh                     # moves to the newest release
    scripts/setup-engine.sh --get-engine         # then build and test as above
    scripts/new-version.py next "What is new"    # the version of Globe, then commit it and push a tag such as v0.3.2

| Folder | Content |
| --- | --- |
| `src/` | The interface, in Rust |
| `bridge/` | The connection to the engine, in C++ |
| `data/` | Icons, style, desktop file and metainfo |
| `packaging/` | What makes the flatpak and the AppImage |
| `scripts/` | Preparing the engine, and running commands in the SDK |
| `tests/` | Tests that use the real program with mouse and keyboard |
| `engine/`, `third_party/`, `build/`, `target/` | Made by the scripts, not part of the source |

### DNS and connections

DNS over HTTPS uses Cloudflare unless you choose another provider, or your own server, in Preferences. There is no
fallback to unencrypted DNS: if the provider cannot be reached, pages do not load. The system still looks up the name of
the provider itself, and names in local domains such as `.lan`.

Connection Recovery keeps websites loading on networks that cut a connection when they read the name of the website in
it. Globe then reconnects with the name sent in two parts, which TLS allows (`src/relay.rs`). The encryption and the
checks of certificates stay the same. The engine makes its connections through a relay inside Globe for this, so it does
not use HTTP/3. It is on by default, and Preferences can turn it off. A proxy set there is used instead of the relay.

### Settings for development

| Variable | Effect |
| --- | --- |
| `GLOBE_DATA_DIR` | Uses another profile, next to a Globe that is running |
| `GLOBE_ENGINE` | Uses the engine in another folder |
| `GLOBE_NO_DMABUF` | Copies frames instead of sharing GPU memory |
| `GLOBE_DEBUG` | Prints what the engine reports |

## Tests

`scripts/sdk.sh 'cargo test'` tests the relay.

`tests/run.sh <output folder> tests/*.steps` drives the real program on private, invisible displays, and saves
screenshots. It needs mutter, PipeWire and GStreamer, and about four scenarios at a time is what a computer can take. Set
`GLOBE` to test another build, such as the AppImage.

`tests/smoke.sh <output folder> build/Globe-x86_64.AppImage` only checks that a page gets drawn, which works without a
graphics card. GitHub uses this one.

## Not there yet

Page translation, and printing.
Requests of pages for these are declined.

With PipeWire 1.6 or newer, pages cannot share the screen and probably not use a camera, until
[Ladybird fixes this](https://github.com/LadybirdBrowser/ladybird/issues/21391).

## Licence

Globe is free software under the [GNU General Public License](LICENSE), version 3 or later.

Ladybird, which Globe is compiled against and comes with, is under the
[BSD 2-Clause licence](LICENSES/Ladybird-BSD-2-Clause.txt). The licences of the other libraries are in `share/licenses` of
the packages.
