// SPDX-License-Identifier: GPL-3.0-or-later
//! What extensions get to know of the bookmarks, the history and the closed tabs, if the user allowed them to. Nothing of
//! incognito windows is ever among it, as none of that is kept.
use crate::{closed, engine::{self, Event}, ffi, store::{self, Page}};
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::ptr;

/// As in Firefox, extensions see no more closed tabs than this.
const CLOSED_TABS: usize = 25;

// The order is that of GbPlaces.
const IDLE_TIME: i64 = 0;
const HISTORY: i64 = 1;
const BOOKMARKS: i64 = 2;
const CLOSED: i64 = 3;
const RESTORE: i64 = 4;

pub fn asked(event: Event) {
    let (id, what) = (event.id, event.a);
    let answer = move |text: Option<&str>, number: u64| {
        let text = text.map(engine::c);
        unsafe { ffi::gb_answer_places(id, what as i32, text.as_ref().map_or(ptr::null(), |text| text.as_ptr()), number) };
    };
    match what {
        IDLE_TIME => drop(glib::spawn_future_local(async move { answer(None, idle_seconds().await.unwrap_or(0)) })),
        HISTORY => {
            let pages: Vec<Value> = store::search_visits(event.text(), event.b, event.c, event.d).into_iter().map(|(page, visits, time)| {
                let mut value = json!({ "url": page.url, "visits": visits, "time": time * 1000 });
                if !page.title.is_empty() {
                    value["title"] = json!(page.title);
                }
                value
            }).collect();
            answer(Some(&Value::Array(pages).to_string()), 0);
        }
        BOOKMARKS => answer(Some(&bookmarks(&store::bookmarks(), store::folder).to_string()), 0),
        CLOSED => {
            let tabs = closed::entries().into_iter().rev().filter(|entry| entry.tabs.len() == 1).take(CLOSED_TABS)
                .map(|entry| json!({ "id": entry.id, "url": entry.tabs[0].page.url, "closedAt": entry.time * 1000 })).collect();
            answer(Some(&Value::Array(tabs).to_string()), 0);
        }
        RESTORE => match closed::restore_tab((event.b != 0).then_some(event.c as u64)) {
            Some(tab) => answer(None, tab.view()),
            None => answer(Some("Could not restore object using sessionId."), 0),
        },
        _ => {}
    }
}

/// The bookmarks as the engine reads them. Each has an ID that stays the same for as long as its address or name does.
fn bookmarks(pages: &[Page], folder: impl Fn(&str) -> Option<String>) -> Value {
    let id = |kind: &str, name: &str| glib::compute_checksum_for_string(glib::ChecksumType::Sha256, &format!("{kind} {name}")).map(|sum| sum[..16].to_owned());
    let (mut items, mut folders): (Vec<Value>, Vec<(String, Vec<Value>)>) = Default::default();
    for page in pages {
        let item = json!({ "type": "bookmark", "id": id("bookmark", &page.url), "url": page.url, "title": page.title });
        match folder(&page.url) {
            None => items.push(item),
            Some(name) => match folders.iter_mut().find(|folder| folder.0 == name) {
                Some(folder) => folder.1.push(item),
                None => folders.push((name, vec![item])),
            },
        }
    }
    folders.sort_by_cached_key(|folder| (folder.0.to_lowercase(), folder.0.clone()));
    items.extend(folders.into_iter().map(|(name, children)| json!({ "type": "folder", "id": id("folder", &name), "title": name, "children": children })));
    Value::Array(items)
}

/// For how long nobody has used the computer, which only the desktop of GNOME tells.
async fn idle_seconds() -> Option<u64> {
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    let answer = bus.call_future(Some("org.gnome.Mutter.IdleMonitor"), "/org/gnome/Mutter/IdleMonitor/Core", "org.gnome.Mutter.IdleMonitor", "GetIdletime",
        None, None, gio::DBusCallFlags::NO_AUTO_START, 1000).await.ok()?;
    Some(answer.child_value(0).get::<u64>()? / 1000)
}

/// Tells the extensions of a page that was visited.
pub fn visited(url: &str) {
    if let Some((title, visits, time)) = store::visits(url) {
        unsafe { ffi::gb_history_visited(engine::c(url).as_ptr(), engine::c(&title).as_ptr(), visits, time * 1000) };
    }
}
/// The same for pages that are no longer in the history.
pub fn forgotten<'a>(urls: impl Iterator<Item = &'a String>) {
    let urls: Vec<_> = urls.map(|url| engine::c(url)).collect();
    let raw: Vec<_> = urls.iter().map(|url| url.as_ptr()).collect();
    if !raw.is_empty() {
        unsafe { ffi::gb_history_removed(false, raw.as_ptr(), raw.len()) };
    }
}
pub fn all_forgotten() {
    unsafe { ffi::gb_history_removed(true, ptr::null(), 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_come_last() {
        let pages = ["b/1", "x", "a/2", "b/3"].map(|url| Page { url: url.into(), title: url.to_uppercase() });
        let items = bookmarks(&pages, |url| url.split_once('/').map(|parts| parts.0.to_owned()));
        let shape = |items: &Value| items.as_array().unwrap().iter().map(|item| item["title"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(shape(&items), ["X", "a", "b"]);
        assert_eq!(shape(&items[2]["children"]), ["B/1", "B/3"]);
        assert_eq!(items[0]["id"], bookmarks(&pages[1..2], |_| None)[0]["id"]);
    }
}
