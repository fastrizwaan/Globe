// SPDX-License-Identifier: GPL-3.0-or-later
//! The tabs and windows that were closed, to open them again, also after Globe was closed.
//!
//! The windows that are open when Globe closes are in the last session instead. They come from there, either as windows
//! or, if those should not reopen by themselves, as the first ones in this list.
use crate::{app, ffi, start_page, store, tab, window::Window};
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};

/// How many are kept. The list of tabs shows no more than this.
const KEPT: usize = 100;

#[derive(Clone)]
pub struct Tab {
    pub id: u64,
    pub page: store::Page,
    icon: Option<gdk::Texture>,
}
impl Tab {
    fn new(page: store::Page, icon: Option<gdk::Texture>) -> Self {
        Self { id: next_id(), page, icon }
    }
    /// One that had nothing to come back to is not worth it.
    pub fn of(tab: &tab::Tab) -> Option<Self> {
        let url = tab.url.borrow().clone();
        let page = store::Page { url, title: tab.title.borrow().clone() };
        (!tab.private && !page.url.is_empty() && page.url != "about:blank").then(|| Self::new(page, tab.icon.borrow().clone()))
    }
    pub fn icon(&self) -> Option<gdk::Texture> {
        self.icon.clone().or_else(|| start_page::saved_icon(&self.page.url))
    }
}

/// A window with its tabs, or a single tab.
#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub tabs: Vec<Tab>,
    pub selected: u32,
    /// When it was closed, in seconds.
    pub time: i64,
    /// The last session has it as well, for as long as no other window opens.
    in_session: bool,
}
impl Entry {
    fn pages(&self) -> (Vec<store::Page>, u32) {
        (self.tabs.iter().map(|tab| tab.page.clone()).collect(), self.selected)
    }
    /// Without some of its tabs. The one that was shown stays so, if it is still there.
    fn retain(&mut self, stays: impl Fn(&Tab) -> bool) {
        let gone_before = self.tabs.iter().take(self.selected as usize).filter(|tab| !stays(tab)).count() as u32;
        self.tabs.retain(stays);
        self.selected = (self.selected - gone_before).min((self.tabs.len() as u32).saturating_sub(1));
    }
}

thread_local! {
    /// The oldest one is the first.
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static LAST_ID: Cell<u64> = const { Cell::new(0) };
}

fn next_id() -> u64 {
    LAST_ID.set(LAST_ID.get() + 1);
    LAST_ID.get()
}
fn now() -> i64 {
    glib::real_time() / 1_000_000
}

pub fn load() {
    let entries = store::closed().into_iter().map(|((pages, selected), time)| entry(pages.into_iter().map(|page| Tab::new(page, None)).collect(), selected, time)).collect();
    ENTRIES.set(entries);
}
fn entry(tabs: Vec<Tab>, selected: u32, time: i64) -> Entry {
    Entry { id: next_id(), tabs, selected, time, in_session: false }
}

/// Saves the list, and shows it where it is on the screen.
fn changed() {
    ENTRIES.with_borrow_mut(|entries| {
        entries.retain(|entry| !entry.tabs.is_empty());
        let surplus = entries.len().saturating_sub(KEPT);
        entries.drain(..surplus);
        store::save_closed(&entries.iter().filter(|entry| !entry.in_session).map(|entry| (entry.pages(), entry.time)).collect::<Vec<_>>());
    });
    app::windows().iter().for_each(|window| window.tab_list.closed_changed());
    unsafe { ffi::gb_closed_tabs_changed() };
}

/// Adds the tabs of a window, or a single tab.
pub fn add(tabs: Vec<Tab>, selected: u32, in_session: bool) {
    if !tabs.is_empty() {
        ENTRIES.with_borrow_mut(|entries| entries.push(Entry { in_session, ..entry(tabs, selected, now()) }));
        changed();
    }
}
/// Adds the windows of the last session, which was over at a time.
pub fn add_session(windows: Vec<(Vec<store::Page>, u32)>, time: i64) {
    ENTRIES.with_borrow_mut(|entries| entries.extend(windows.into_iter().map(|(pages, selected)| entry(pages.into_iter().map(|page| Tab::new(page, None)).collect(), selected, time))));
    changed();
}
/// The last session is about to be replaced by another one.
pub fn session_goes() {
    ENTRIES.with_borrow_mut(|entries| entries.iter_mut().for_each(|entry| entry.in_session = false));
    changed();
}
/// The tab that was closed last was all of the session. Returns what there is to save of it.
pub fn last_is_session(id: u64) -> Option<(Vec<store::Page>, u32)> {
    let pages = ENTRIES.with_borrow_mut(|entries| {
        let entry = entries.last_mut().filter(|entry| entry.tabs.iter().any(|tab| tab.id == id))?;
        entry.in_session = true;
        Some(entry.pages())
    });
    changed();
    pages
}

pub fn entries() -> Vec<Entry> {
    ENTRIES.with_borrow(Clone::clone)
}

/// Takes what is about to be opened again: the last one, unless it says which window or tab.
fn take(id: Option<u64>) -> Option<Entry> {
    let taken = ENTRIES.with_borrow_mut(|entries| {
        let Some(id) = id else { return entries.pop() };
        if let Some(index) = entries.iter().position(|entry| entry.id == id) {
            return Some(entries.remove(index));
        }
        let from = entries.iter_mut().find(|entry| entry.tabs.iter().any(|tab| tab.id == id))?;
        let tab = from.tabs.iter().find(|tab| tab.id == id)?.clone();
        from.retain(|tab| tab.id != id);
        Some(entry(vec![tab], 0, from.time))
    });
    changed();
    taken
}

/// Opens a closed window or tab: the last one, unless it says which.
pub fn reopen(window: &Window, id: Option<u64>) {
    let Some(entry) = take(id) else { return };
    // Nothing goes from other windows to an incognito one, which would not keep it.
    let other = window.private.then(|| app::windows().into_iter().rev().find(|window| !window.private).unwrap_or_else(|| app::new_empty_window(false)));
    let window = other.as_ref().unwrap_or(window);
    if let [tab] = &entry.tabs[..] {
        window.add_tab(None, true).load(&tab.page.url);
        if other.is_some() {
            window.present();
        }
        return;
    }
    let (pages, selected) = entry.pages();
    // It takes the place of a window that has nothing but the start page, such as the one that Globe has just opened with.
    let empty = window.only_start_page();
    let place = if empty.is_some() || window.has_no_tabs() { window.clone() } else { app::new_empty_window(false) };
    place.fill(&pages, selected, empty.as_ref());
    place.present();
}

/// Opens a tab that was closed by itself for an extension: the last one, unless it says which.
pub fn restore_tab(id: Option<u64>) -> Option<tab::Tab> {
    let id = entries().iter().rev().find(|entry| entry.tabs.len() == 1 && id.is_none_or(|id| entry.id == id))?.id;
    let entry = take(Some(id))?;
    let usable = |window: &Window| !window.private && !window.closing.get();
    let window = app::active_window().filter(usable).or_else(|| app::windows().into_iter().rev().find(usable));
    let new = window.is_none();
    let window = window.unwrap_or_else(|| app::new_empty_window(false));
    let tab = window.add_tab(None, true);
    tab.load(&entry.tabs[0].page.url);
    if new {
        window.present();
    }
    Some(tab)
}

fn forget(goes: impl Fn(&Entry, &Tab) -> bool) {
    ENTRIES.with_borrow_mut(|entries| for entry in entries {
        let before = entry.clone();
        entry.retain(|tab| !goes(&before, tab));
    });
    changed();
}
/// Forgets a window or a tab.
pub fn forget_one(id: u64) {
    forget(|entry, tab| entry.id == id || tab.id == id);
}
pub fn forget_all() {
    forget(|_, _| true);
}
/// Forgets all with a page that goes from the history.
pub fn forget_pages(goes: impl Fn(&str) -> bool) {
    forget(|_, tab| goes(&tab.page.url));
}
/// Forgets what was closed since a time, in seconds, and some pages.
pub fn forget_since(time: i64, pages: &std::collections::HashSet<String>) {
    forget(|entry, tab| entry.time >= time || pages.contains(&tab.page.url));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(names: &str) -> Vec<Tab> {
        names.chars().map(|name| Tab::new(store::Page { url: name.into(), title: String::new() }, None)).collect()
    }
    fn names(entry: &Entry) -> String {
        entry.tabs.iter().map(|tab| tab.page.url.as_str()).collect()
    }

    #[test]
    fn the_shown_tab_stays() {
        for (selected, gone, left, shown) in [(2, "a", "bcd", 1), (2, "d", "abc", 2), (2, "c", "abd", 2), (3, "d", "abc", 2), (0, "a", "bcd", 0), (3, "abc", "d", 0), (1, "abcd", "", 0)] {
            let mut entry = entry(tabs("abcd"), selected, 0);
            entry.retain(|tab| !gone.contains(&tab.page.url));
            assert_eq!((names(&entry).as_str(), entry.selected), (left, shown), "without {gone}");
        }
    }

    #[test]
    fn ids_are_not_used_again() {
        let (one, two) = (entry(tabs("ab"), 0, 0), entry(tabs("c"), 0, 0));
        let mut ids = vec![one.id, two.id, one.tabs[0].id, one.tabs[1].id, two.tabs[0].id];
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 5);
    }
}
