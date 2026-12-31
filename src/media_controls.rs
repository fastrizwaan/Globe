// SPDX-License-Identifier: GPL-3.0-or-later
//! Tells the desktop what plays, so that its media controls and the keys for them work (MPRIS, https://specifications.freedesktop.org/mpris).
use crate::{APP_ID, app, engine::Event, ffi};
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, path::PathBuf, time::Instant};

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const INTERFACES: &str = r#"<node>
<interface name="org.mpris.MediaPlayer2">
  <method name="Raise"/><method name="Quit"/>
  <property name="CanQuit" type="b" access="read"/><property name="CanRaise" type="b" access="read"/><property name="HasTrackList" type="b" access="read"/>
  <property name="Identity" type="s" access="read"/><property name="DesktopEntry" type="s" access="read"/>
  <property name="SupportedUriSchemes" type="as" access="read"/><property name="SupportedMimeTypes" type="as" access="read"/>
</interface>
<interface name="org.mpris.MediaPlayer2.Player">
  <method name="Next"/><method name="Previous"/><method name="Pause"/><method name="PlayPause"/><method name="Stop"/><method name="Play"/>
  <method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
  <method name="SetPosition"><arg name="TrackId" type="o" direction="in"/><arg name="Position" type="x" direction="in"/></method>
  <method name="OpenUri"><arg name="Uri" type="s" direction="in"/></method>
  <signal name="Seeked"><arg name="Position" type="x"/></signal>
  <property name="PlaybackStatus" type="s" access="read"/><property name="Rate" type="d" access="read"/>
  <property name="MinimumRate" type="d" access="read"/><property name="MaximumRate" type="d" access="read"/>
  <property name="Metadata" type="a{sv}" access="read"/><property name="Volume" type="d" access="read"/>
  <property name="Position" type="x" access="read"><annotation name="org.freedesktop.DBus.Property.EmitsChangedSignal" value="false"/></property>
  <property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/>
  <property name="CanPlay" type="b" access="read"/><property name="CanPause" type="b" access="read"/>
  <property name="CanSeek" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
</interface></node>"#;

// As in the engine.
const PLAY: i32 = 0;
const PAUSE: i32 = 1;
const SEEK_BACKWARD: i32 = 2;
const SEEK_FORWARD: i32 = 3;
const PREVIOUS: i32 = 4;
const NEXT: i32 = 5;
const STOP: i32 = 7;
const SEEK_TO: i32 = 8;

struct Media {
    title: String,
    artist: String,
    album: String,
    plays: bool,
    /// In microseconds, if it has an end.
    length: Option<i64>,
    position: i64,
    at: Instant,
    rate: f64,
    actions: i64,
}
#[derive(Default)]
struct Player {
    media: Option<Media>,
    art: Option<PathBuf>,
    art_count: u32,
    connection: Option<gio::DBusConnection>,
    objects: Vec<gio::RegistrationId>,
    name: Option<gio::OwnerId>,
}
thread_local!(static PLAYER_STATE: RefCell<Player> = RefCell::default());

impl Media {
    fn can(&self, action: i32) -> bool {
        self.actions & 1 << action != 0
    }
    fn position(&self) -> i64 {
        let passed = if self.plays { (self.at.elapsed().as_micros() as f64 * self.rate) as i64 } else { 0 };
        (self.position + passed).clamp(0, self.length.unwrap_or(i64::MAX))
    }
}

/// The picture for what plays, which comes just before the rest.
pub fn art_arrived(event: Event) {
    let picture = event.data.filter(|_| event.a > 0 && event.b > 0).map(|data| {
        gdk::MemoryTexture::new(event.a as i32, event.b as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(data), event.c as usize).save_to_png_bytes()
    });
    PLAYER_STATE.with_borrow_mut(|player| {
        remove_art(player);
        let Some(picture) = picture else { return };
        // Programs outside of a sandbox see this folder of it at the same place.
        let shared = glib::user_runtime_dir().join("app").join(APP_ID);
        let folder = if shared.is_dir() { shared } else { glib::user_runtime_dir() };
        player.art_count += 1;
        // Desktops keep a picture for as long as its address stays the same.
        let path = folder.join(format!("globe-media-{}-{}.png", std::process::id(), player.art_count));
        if std::fs::write(&path, &picture).is_ok() {
            player.art = Some(path);
        }
    });
}

fn remove_art(player: &mut Player) {
    if let Some(path) = player.art.take() {
        let _ = std::fs::remove_file(path);
    }
}

pub fn update(event: Event) {
    // Nothing plays any more.
    if event.id == 0 {
        return stop();
    }
    // The engine does not always know the position, such as just after a pause. It is where it was then, in the same media.
    let known = PLAYER_STATE.with_borrow(|player| player.media.as_ref().filter(|media| media.title == event.text()).map(|media| (media.position(), media.length)));
    let (position, length) = if event.c >= 0 { (event.c, event.b) } else { known.map_or((0, -1), |(position, length)| (position, length.unwrap_or(-1))) };
    let media = Media {
        title: event.s1.unwrap_or_default(), artist: event.s2.unwrap_or_default(), album: event.s3.unwrap_or_default(),
        plays: event.a != 0, length: (length >= 0).then_some(length), position, at: Instant::now(),
        // The engine says 0 for what is paused, which desktops may not be told.
        rate: if event.x > 0.0 { event.x } else { 1.0 }, actions: event.d,
    };
    // The position goes on by itself, and is only told if it jumped.
    let jumped = PLAYER_STATE.with_borrow_mut(|player| player.media.replace(media).is_none_or(|before| (before.position() - position).abs() > 1_000_000));
    start();
    let Some(connection) = PLAYER_STATE.with_borrow(|player| player.connection.clone()) else { return };
    let changed = glib::VariantDict::new(None);
    for name in ["PlaybackStatus", "Metadata", "Rate", "MinimumRate", "MaximumRate", "CanGoNext", "CanGoPrevious", "CanPlay", "CanPause", "CanSeek"] {
        changed.insert_value(name, &property(name));
    }
    let _ = connection.emit_signal(None, PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged", Some(&(PLAYER, changed, Vec::<String>::new()).to_variant()));
    if jumped {
        let _ = connection.emit_signal(None, PATH, PLAYER, "Seeked", Some(&(position,).to_variant()));
    }
}

fn start() {
    if PLAYER_STATE.with_borrow(|player| player.connection.is_some()) {
        return;
    }
    let Ok(connection) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    let node = gio::DBusNodeInfo::for_xml(INTERFACES).expect("the interfaces are valid");
    let objects = ["org.mpris.MediaPlayer2", PLAYER].iter().filter_map(|name| {
        connection.register_object(PATH, &node.lookup_interface(name)?)
            .method_call(|_, _, _, _, method, parameters, invocation| {
                call(method, &parameters);
                invocation.return_value(None);
            })
            .property(|_, _, _, _, name| property(name))
            .build().ok()
    }).collect();
    // A second Globe with a profile of its own has to have another name.
    let name = format!("org.mpris.MediaPlayer2.{APP_ID}{}", if app::is_unique() { String::new() } else { format!(".instance{}", std::process::id()) });
    let owner = gio::bus_own_name_on_connection(&connection, &name, gio::BusNameOwnerFlags::NONE, |_, _| {}, |_, _| {});
    PLAYER_STATE.with_borrow_mut(|player| {
        player.objects = objects;
        player.name = Some(owner);
        player.connection = Some(connection);
    });
}

/// Takes the controls away from the desktop.
pub fn stop() {
    let (connection, objects, name) = PLAYER_STATE.with_borrow_mut(|player| {
        remove_art(player);
        player.media = None;
        (player.connection.take(), std::mem::take(&mut player.objects), player.name.take())
    });
    if let Some(name) = name {
        gio::bus_unown_name(name);
    }
    if let Some(connection) = connection {
        for object in objects {
            let _ = connection.unregister_object(object);
        }
    }
}

fn call(method: &str, parameters: &glib::Variant) {
    let state = PLAYER_STATE.with_borrow(|player| player.media.as_ref().map(|media| (media.plays, media.actions, media.position())));
    let Some((plays, actions, position)) = state else { return };
    // The value is in seconds, for those that need one.
    let act = |action: i32, value: f64| if actions & 1 << action != 0 {
        unsafe { ffi::gb_media_action(action, value) };
    };
    match method {
        "Play" => act(PLAY, 0.0),
        "Pause" => act(PAUSE, 0.0),
        "PlayPause" => act(if plays { PAUSE } else { PLAY }, 0.0),
        "Stop" => act(if actions & 1 << STOP != 0 { STOP } else { PAUSE }, 0.0),
        "Next" => act(NEXT, 0.0),
        "Previous" => act(PREVIOUS, 0.0),
        "Seek" => if let Some((by,)) = parameters.get::<(i64,)>() {
            if actions & 1 << SEEK_TO != 0 {
                act(SEEK_TO, (position + by).max(0) as f64 / 1e6);
            } else {
                act(if by < 0 { SEEK_BACKWARD } else { SEEK_FORWARD }, by.abs() as f64 / 1e6);
            }
        },
        "SetPosition" => if let Some((_, to)) = parameters.get::<(glib::variant::ObjectPath, i64)>() {
            act(SEEK_TO, to.max(0) as f64 / 1e6);
        },
        "Raise" => if let Some(window) = app::active_window() {
            window.present();
        },
        _ => {}
    }
}

fn property(name: &str) -> glib::Variant {
    PLAYER_STATE.with_borrow(|player| {
        let can = |action: i32| player.media.as_ref().is_some_and(|media| media.can(action));
        match name {
            "Identity" => "Globe".to_variant(),
            "DesktopEntry" => APP_ID.to_variant(),
            "SupportedUriSchemes" | "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
            "CanRaise" | "CanControl" => true.to_variant(),
            "CanQuit" | "HasTrackList" => false.to_variant(),
            "PlaybackStatus" => player.media.as_ref().map_or("Stopped", |media| if media.plays { "Playing" } else { "Paused" }).to_variant(),
            "Rate" => player.media.as_ref().map_or(1.0, |media| media.rate).to_variant(),
            "MinimumRate" => player.media.as_ref().map_or(1.0, |media| media.rate.min(1.0)).to_variant(),
            "MaximumRate" => player.media.as_ref().map_or(1.0, |media| media.rate.max(1.0)).to_variant(),
            "Volume" => 1.0f64.to_variant(),
            "Position" => player.media.as_ref().map_or(0, Media::position).to_variant(),
            "CanGoNext" => can(NEXT).to_variant(),
            "CanGoPrevious" => can(PREVIOUS).to_variant(),
            "CanPlay" => can(PLAY).to_variant(),
            "CanPause" => can(PAUSE).to_variant(),
            "CanSeek" => (can(SEEK_TO) || can(SEEK_FORWARD) && can(SEEK_BACKWARD)).to_variant(),
            _ => {
                let data = glib::VariantDict::new(None);
                if let Some(media) = &player.media {
                    data.insert_value("mpris:trackid", &glib::variant::ObjectPath::try_from("/io/github/fastrizwaan/Globe/media".to_owned()).unwrap().to_variant());
                    data.insert("xesam:title", media.title.as_str());
                    if !media.artist.is_empty() {
                        data.insert("xesam:artist", vec![media.artist.clone()]);
                    }
                    if !media.album.is_empty() {
                        data.insert("xesam:album", media.album.as_str());
                    }
                    if let Some(length) = media.length {
                        data.insert("mpris:length", length);
                    }
                    if let Some(art) = &player.art {
                        data.insert("mpris:artUrl", gio::File::for_path(art).uri().as_str());
                    }
                }
                data.to_variant()
            }
        }
    })
}
