// SPDX-License-Identifier: GPL-3.0-or-later
//! What Globe remembers: settings, bookmarks, history and the last session. The engine keeps cookies, site data,
//! permissions and zoom levels in its own profile.
use gtk::glib;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{HashMap, HashSet}, ffi::OsString, fs, os::unix::ffi::{OsStrExt, OsStringExt}, path::{Path, PathBuf}};

pub struct SearchEngine {
    pub name: &'static str,
    pub url: &'static str,
    /// Whether the engine knows where to ask it for suggestions, by this name.
    pub suggests: bool,
}
impl SearchEngine {
    pub fn search(&self, query: &str) -> String {
        self.url.replace("{}", &glib::Uri::escape_string(query.trim(), None, false))
    }
    /// The name of its icon, which is its first letter.
    pub fn icon(&self) -> String {
        format!("globe-search-{}-symbolic", self.name.to_lowercase())
    }
}
pub const SEARCH_ENGINES: &[SearchEngine] = &[
    SearchEngine { name: "DuckDuckGo", url: "https://duckduckgo.com/?q={}", suggests: true },
    SearchEngine { name: "Google", url: "https://www.google.com/search?q={}", suggests: true },
    SearchEngine { name: "Bing", url: "https://www.bing.com/search?q={}", suggests: true },
    SearchEngine { name: "Brave", url: "https://search.brave.com/search?q={}", suggests: true },
    SearchEngine { name: "Ecosia", url: "https://www.ecosia.org/search?q={}", suggests: true },
    SearchEngine { name: "Startpage", url: "https://www.startpage.com/search?q={}", suggests: true },
    SearchEngine { name: "Wikipedia", url: "https://en.wikipedia.org/w/index.php?search={}", suggests: false },
];

#[derive(Clone, Debug)]
pub struct Page {
    pub url: String,
    pub title: String,
}

/// A download that is over, whether or not it was completed.
#[derive(Clone, Debug)]
pub struct Download {
    pub id: i64,
    pub url: String,
    pub path: PathBuf,
    pub size: i64,
    pub status: i64,
    pub time: i64,
}

struct Store {
    settings: Value,
    bookmarks: Vec<Page>,
    /// The folders of bookmarks, by the address. Those without one are not here.
    folders: HashMap<String, String>,
    history: Connection,
}

thread_local!(static STORE: RefCell<Option<Store>> = const { RefCell::new(None) });

pub fn data_dir() -> PathBuf {
    std::env::var_os("GLOBE_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| glib::user_data_dir().join("globe"))
}

fn read(name: &str) -> Option<Value> {
    read_file(&data_dir().join(name))
}
/// One that cannot be understood is put aside, as the next change would replace it with an empty one.
fn read_file(path: &Path) -> Option<Value> {
    let error = match fs::read(path).map(|text| serde_json::from_slice(&text)) {
        Ok(Ok(value)) => return Some(value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.to_string(),
    };
    let aside = (1..).map(|n| path.with_extension(format!("damaged-{n}.json"))).find(|aside| !aside.exists())?;
    eprintln!("Globe: cannot read {}, which becomes {}: {error}", path.display(), aside.display());
    if let Err(error) = fs::rename(path, &aside) {
        eprintln!("Globe: cannot rename it: {error}");
    }
    None
}

/// Replaces a file in one step, so that a crash leaves either the old one or the new one.
fn write(name: &str, value: &Value) {
    let path = data_dir().join(name);
    let temporary = path.with_extension("tmp");
    let text = serde_json::to_vec_pretty(value).unwrap();
    if let Err(error) = fs::write(&temporary, text).and_then(|_| fs::rename(&temporary, &path)) {
        eprintln!("Globe: cannot save {}: {error}", path.display());
    }
}

fn open_history(path: &Path) -> rusqlite::Result<Connection> {
    let database = Connection::open(path)?;
    database.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS pages (url TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '',
             visits INTEGER NOT NULL DEFAULT 0, last_visit INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS pages_by_visit ON pages (last_visit DESC);
         CREATE TABLE IF NOT EXISTS downloads (id INTEGER PRIMARY KEY AUTOINCREMENT, url TEXT NOT NULL, path BLOB NOT NULL,
             size INTEGER NOT NULL, status INTEGER NOT NULL, time INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS pictures (url TEXT PRIMARY KEY, png BLOB NOT NULL) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS icons (host TEXT PRIMARY KEY, png BLOB NOT NULL) WITHOUT ROWID;",
    )?;
    Ok(database)
}

pub fn open() {
    use std::os::unix::fs::PermissionsExt;
    let directory = data_dir();
    if let Err(error) = fs::create_dir_all(&directory) {
        eprintln!("Globe: cannot create {}: {error}", directory.display());
    }
    let _ = fs::set_permissions(&directory, fs::Permissions::from_mode(0o700));
    let history = open_history(&directory.join("history.sqlite")).unwrap_or_else(|error| {
        eprintln!("Globe: cannot open the history ({error}), so it only lasts until Globe is closed");
        open_history(Path::new(":memory:")).expect("SQLite works in memory")
    });
    let saved = read("bookmarks.json").and_then(|value| value.as_array().cloned()).unwrap_or_default();
    let bookmarks = saved.iter().filter_map(page_from_json).collect();
    let folders = saved.iter().filter_map(|value| Some((value["url"].as_str()?.into(), value["folder"].as_str()?.into()))).collect();
    let settings = read("settings.json").filter(Value::is_object).unwrap_or_else(|| json!({}));
    STORE.set(Some(Store { settings, bookmarks, folders, history }));
}

fn with<R>(run: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with_borrow_mut(|store| run(store.as_mut().expect("the store is open")))
}

fn page_from_json(value: &Value) -> Option<Page> {
    Some(Page { url: value["url"].as_str()?.into(), title: value["title"].as_str().unwrap_or("").into() })
}

pub fn text(key: &str) -> Option<String> {
    with(|store| store.settings[key].as_str().map(String::from))
}
/// How windows look. Except in the styles of GNOME and Safari, the tabs are at the top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Gnome,
    Chrome,
    Edge,
    Firefox,
    Safari,
}
impl Style {
    pub const ALL: [Style; 5] = [Style::Gnome, Style::Chrome, Style::Edge, Style::Firefox, Style::Safari];
    /// Its name in the settings, which is also the class of its windows.
    pub fn name(self) -> &'static str {
        match self {
            Style::Gnome => "gnome",
            Style::Chrome => "chrome",
            Style::Edge => "edge",
            Style::Firefox => "firefox",
            Style::Safari => "safari",
        }
    }
}
impl Style {
    /// Whether the tabs are at the top.
    pub fn is_strip(self) -> bool {
        !matches!(self, Style::Gnome | Style::Safari)
    }
    /// The one of the window that a widget is in.
    pub fn of(widget: &impl gtk::prelude::IsA<gtk::Widget>) -> Style {
        use gtk::prelude::WidgetExt;
        let root = widget.root();
        Style::ALL.into_iter().skip(1).find(|style| root.as_ref().is_some_and(|root| root.has_css_class(style.name()))).unwrap_or(Style::Gnome)
    }
    /// The name of an icon, which is another one in the styles that have their own.
    pub fn icon(self, name: &str, otherwise: &str) -> String {
        // Chrome has the same arrows and stars as Firefox.
        let like = if self == Style::Chrome && matches!(name, "back" | "forward" | "reload" | "star" | "starred") { Style::Firefox } else { self };
        if matches!(like, Style::Edge | Style::Firefox) { format!("globe-{}-{name}-symbolic", like.name()) } else { otherwise.to_owned() }
    }
}
pub fn style() -> Style {
    let name = text("layout");
    Style::ALL.into_iter().find(|style| Some(style.name()) == name.as_deref()).unwrap_or(Style::Chrome)
}
/// Of the other browsers, only Safari has a button for an overview of the tabs. The user can say otherwise.
pub fn shows_overview_button() -> bool {
    flag("overview-button", !style().is_strip())
}
pub fn flag(key: &str, default: bool) -> bool {
    with(|store| store.settings[key].as_bool().unwrap_or(default))
}
pub fn number(key: &str, default: i64) -> i64 {
    with(|store| store.settings[key].as_i64().unwrap_or(default))
}
pub fn set(key: &str, value: impl Into<Value>) {
    let value = value.into();
    with(|store| {
        if store.settings[key] != value {
            store.settings[key] = value;
            write("settings.json", &store.settings);
        }
    });
}

pub fn search_engine() -> &'static SearchEngine {
    let name = text("search-engine");
    SEARCH_ENGINES.iter().find(|engine| Some(engine.name) == name.as_deref()).unwrap_or(&SEARCH_ENGINES[0])
}
pub fn search_url(query: &str) -> String {
    search_engine().search(query)
}

pub fn bookmarks() -> Vec<Page> {
    with(|store| store.bookmarks.clone())
}
pub fn has_bookmarks() -> bool {
    with(|store| !store.bookmarks.is_empty())
}
pub fn is_bookmarked(url: &str) -> bool {
    with(|store| store.bookmarks.iter().any(|page| page.url == url))
}
/// Changes a bookmark where it is in the list.
pub fn change_bookmark(url: &str, changed: Page) {
    with(|store| {
        if changed.url != url {
            store.bookmarks.retain(|page| page.url != changed.url);
        }
        if let Some(page) = store.bookmarks.iter_mut().find(|page| page.url == url) {
            // The picture stays, unless it is of another website.
            if host(url) == host(&changed.url) {
                log(store.history.execute("UPDATE OR REPLACE pictures SET url = ?2 WHERE url = ?1", params![url, changed.url]));
            }
            if let Some(folder) = store.folders.remove(url) {
                store.folders.insert(changed.url.clone(), folder);
            }
            *page = changed;
        }
    });
    save_bookmarks();
}
pub fn set_bookmark(url: &str, title: Option<&str>) {
    with(|store| {
        store.bookmarks.retain(|page| page.url != url);
        store.folders.remove(url);
        if let Some(title) = title {
            store.bookmarks.push(Page { url: url.into(), title: title.into() });
        }
    });
    save_bookmarks();
}
/// The folder that a bookmark is in, if it is in one.
pub fn folder(url: &str) -> Option<String> {
    with(|store| store.folders.get(url).cloned())
}
/// The folders that have bookmarks, by their names.
pub fn folders() -> Vec<String> {
    let mut folders: Vec<String> = with(|store| store.folders.values().cloned().collect());
    folders.sort_by_key(|folder| (folder.to_lowercase(), folder.clone()));
    folders.dedup();
    folders
}
pub fn set_folder(url: &str, folder: Option<String>) {
    with(|store| match folder {
        Some(folder) => store.folders.insert(url.into(), folder),
        None => store.folders.remove(url),
    });
    save_bookmarks();
}
/// Moves a bookmark to where another one is. Returns whether it did.
pub fn move_bookmark(url: &str, to: &str) -> bool {
    let moved = with(|store| {
        let place = |url: &str| store.bookmarks.iter().position(|page| page.url == url);
        let (Some(from), Some(to)) = (place(url), place(to)) else { return false };
        let page = store.bookmarks.remove(from);
        store.bookmarks.insert(to, page);
        from != to
    });
    if moved {
        save_bookmarks();
    }
    moved
}
fn save_bookmarks() {
    with(|store| {
        let list = store.bookmarks.iter().map(|page| {
            let mut value = json!({ "url": page.url, "title": page.title });
            if let Some(folder) = store.folders.get(&page.url) {
                value["folder"] = json!(folder);
            }
            value
        }).collect();
        write("bookmarks.json", &Value::Array(list));
    });
    forget_unused_pictures();
    forget_unused_icons();
}

fn log<T>(result: rusqlite::Result<T>) -> Option<T> {
    result.inspect_err(|error| eprintln!("Globe: history: {error}")).ok()
}

pub fn visit(url: &str, title: &str) {
    if !url.starts_with("http") {
        return;
    }
    let now = glib::real_time() / 1_000_000;
    with(|store| log(store.history.execute(
        "INSERT INTO pages (url, title, visits, last_visit) VALUES (?1, ?2, 1, ?3)
         ON CONFLICT (url) DO UPDATE SET visits = visits + 1, last_visit = ?3,
             title = CASE WHEN ?2 = '' THEN title ELSE ?2 END",
        params![url, title, now],
    )));
}
pub fn retitle(url: &str, title: &str) {
    with(|store| log(store.history.execute("UPDATE pages SET title = ?2 WHERE url = ?1", params![url, title])));
}

fn query(sql: &str, parameters: impl rusqlite::Params) -> Vec<(Page, i64)> {
    with(|store| {
        let run = || -> rusqlite::Result<Vec<_>> {
            store.history.prepare_cached(sql)?
                .query_map(parameters, |row| Ok((Page { url: row.get(0)?, title: row.get(1)? }, row.get(2)?)))?
                .collect()
        };
        log(run()).unwrap_or_default()
    })
}

/// The pages whose address or title has every word of the text, with the time of the last visit.
pub fn search_history(text: &str, limit: i64) -> Vec<(Page, i64)> {
    let words: Vec<String> = text.split_whitespace()
        .map(|word| format!("%{}%", word.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
        .collect();
    let filter: String = (1..=words.len()).map(|i| format!(" AND (url LIKE ?{i} ESCAPE '\\' OR title LIKE ?{i} ESCAPE '\\')")).collect();
    query(&format!("SELECT url, title, last_visit FROM pages WHERE 1{filter} ORDER BY last_visit DESC LIMIT {limit}"), rusqlite::params_from_iter(words))
}
/// The same for an extension, between two times in milliseconds. With the number of visits, and the last one in seconds.
pub fn search_visits(text: &str, since: i64, until: i64, limit: i64) -> Vec<(Page, i64, i64)> {
    // No visit is known to be earlier than at the end of its second.
    let found = search_history(text, -1).into_iter().filter(|(_, time)| time * 1000 + 999 >= since && time * 1000 <= until).take(limit.max(0) as usize);
    found.filter_map(|(page, time)| Some((visits(&page.url)?.1, page, time))).map(|(visits, page, time)| (page, visits, time)).collect()
}
/// The title of a page, how often it was visited, and when last, in seconds.
pub fn visits(url: &str) -> Option<(String, i64, i64)> {
    with(|store| log(store.history.query_row("SELECT title, visits, last_visit FROM pages WHERE url = ?1", [url], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional())).flatten()
}
/// The same for the location entry, with the pages that are visited most in front.
pub fn suggest(text: &str, limit: usize) -> Vec<Page> {
    let mut found = search_history(text, 200);
    let ranks: Vec<(Page, i64)> = query("SELECT url, title, visits FROM pages ORDER BY visits DESC LIMIT 500", []);
    let visits = |page: &Page| ranks.iter().find(|other| other.0.url == page.url).map_or(0, |other| other.1);
    found.sort_by_key(|(page, _)| std::cmp::Reverse(visits(page)));
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let matches = |page: &Page| {
        let haystack = format!("{} {}", page.url, page.title).to_lowercase();
        words.iter().all(|word| haystack.contains(word))
    };
    let mut result: Vec<Page> = bookmarks().into_iter().filter(matches).take(3).collect();
    for (page, _) in found {
        if result.len() >= limit {
            break;
        }
        if !result.iter().any(|other| other.url == page.url) {
            result.push(page);
        }
    }
    result
}
/// The title of a page, if the history or a bookmark has it.
pub fn title(url: &str) -> Option<String> {
    let page = query("SELECT url, title, visits FROM pages WHERE url = ?1", [url]).pop().map(|(page, _)| page);
    page.or_else(|| bookmarks().into_iter().find(|page| page.url == url)).map(|page| page.title)
}
/// Pages of websites whose name may start with a text, and how often they were visited.
pub fn pages_of_sites(start: &str) -> Vec<(Page, i64)> {
    // The history has names in other scripts in their encoded form.
    let start = if start.is_ascii() { start.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_") } else { "%xn--".to_owned() };
    let mut pages = query("SELECT url, title, visits FROM pages WHERE url LIKE ?1 ESCAPE '\\' OR url LIKE ?2 ESCAPE '\\'", [format!("http%://{start}%"), format!("http%://www.{start}%")]);
    pages.extend(bookmarks().into_iter().map(|page| (page, 0)));
    pages
}
pub fn most_visited(limit: usize) -> Vec<Page> {
    let (mut sites, mut hosts) = (Vec::new(), HashSet::new());
    for (page, _) in query("SELECT url, title, visits FROM pages ORDER BY visits DESC, last_visit DESC LIMIT 5000", []) {
        if hosts.insert(host(&page.url)) {
            sites.push(page);
        }
        if sites.len() == limit {
            break;
        }
    }
    sites
}
pub fn forget(url: &str) {
    with(|store| log(store.history.execute("DELETE FROM pages WHERE url = ?1", [url])));
    forget_unused_icons();
}
/// Forgets all pages of a website. Returns their addresses.
pub fn forget_site(host: &str) -> Vec<String> {
    let pages: Vec<String> = query("SELECT url, title, visits FROM pages", []).into_iter().map(|(page, _)| page.url).filter(|url| self::host(url) == host).collect();
    with(|store| for url in &pages {
        log(store.history.execute("DELETE FROM pages WHERE url = ?1", [url]));
    });
    forget_unused_icons();
    pages
}
/// Forgets the pages visited since a time, in seconds. Returns their addresses.
pub fn forget_since(time: i64) -> HashSet<String> {
    let pages = query("SELECT url, title, visits FROM pages WHERE last_visit >= ?1", [time]).into_iter().map(|(page, _)| page.url).collect();
    with(|store| log(store.history.execute("DELETE FROM pages WHERE last_visit >= ?1", [time])));
    forget_unused_icons();
    pages
}

/// Keeps the icon of a website for the start page, as long as the history has a page of it.
pub fn set_icon(url: &str, png: &[u8]) {
    let host = host(url);
    if url.starts_with("http") && !host.is_empty() {
        with(|store| log(store.history.execute("INSERT OR REPLACE INTO icons (host, png) VALUES (?1, ?2)", params![host, png])));
    }
}
pub fn icon(host: &str) -> Option<Vec<u8>> {
    with(|store| log(store.history.query_row("SELECT png FROM icons WHERE host = ?1", [host], |row| row.get(0)).optional())).flatten()
}
/// What a bookmarked page looked like, for the start page.
pub fn set_picture(url: &str, png: &[u8]) {
    if is_bookmarked(url) {
        with(|store| log(store.history.execute("INSERT OR REPLACE INTO pictures (url, png) VALUES (?1, ?2)", params![url, png])));
    }
}
pub fn picture(url: &str) -> Option<Vec<u8>> {
    with(|store| log(store.history.query_row("SELECT png FROM pictures WHERE url = ?1", [url], |row| row.get(0)).optional())).flatten()
}
pub fn forget_pictures() {
    with(|store| log(store.history.execute("DELETE FROM pictures", [])));
}
fn forget_unused_pictures() {
    with(|store| {
        let run = || -> rusqlite::Result<()> {
            let urls: Vec<String> = store.history.prepare("SELECT url FROM pictures")?.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
            for url in urls.iter().filter(|url| !store.bookmarks.iter().any(|page| page.url == **url)) {
                store.history.execute("DELETE FROM pictures WHERE url = ?1", [url])?;
            }
            Ok(())
        };
        log(run());
    });
}
/// An icon says which website was visited, so it goes with the last page of it, unless there is a bookmark.
fn forget_unused_icons() {
    let visited: HashSet<String> = query("SELECT url, title, visits FROM pages", []).iter().map(|(page, _)| host(&page.url))
        .chain(bookmarks().iter().map(|page| host(&page.url))).collect();
    with(|store| {
        let run = || -> rusqlite::Result<()> {
            let hosts: Vec<String> = store.history.prepare("SELECT host FROM icons")?.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
            for host in hosts.iter().filter(|host| !visited.contains(*host)) {
                store.history.execute("DELETE FROM icons WHERE host = ?1", [host])?;
            }
            Ok(())
        };
        log(run());
    });
}

/// Remembers how a download ended, in place of how an earlier try did if that is given. Returns the id to give then.
pub fn add_download(earlier: Option<i64>, url: &str, path: &Path, size: i64, status: i64) -> Option<i64> {
    let now = glib::real_time() / 1_000_000;
    with(|store| log(store.history.execute(
        "INSERT OR REPLACE INTO downloads (id, url, path, size, status, time) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![earlier, url, path.as_os_str().as_bytes(), size, status, now],
    )).map(|_| store.history.last_insert_rowid()))
}
/// The downloads whose file name or address has every word of the text, which is in lower case. The latest are first.
pub fn search_downloads(text: &str, limit: usize) -> Vec<Download> {
    let all = with(|store| {
        let run = || -> rusqlite::Result<Vec<_>> {
            store.history.prepare_cached("SELECT id, url, path, size, status, time FROM downloads ORDER BY time DESC, id DESC")?
                .query_map([], |row| Ok(Download {
                    id: row.get(0)?, url: row.get(1)?, path: OsString::from_vec(row.get(2)?).into(), size: row.get(3)?, status: row.get(4)?, time: row.get(5)?,
                }))?
                .collect()
        };
        log(run()).unwrap_or_default()
    });
    let matches = |download: &Download| {
        let name = download.path.file_name().unwrap_or_default().to_string_lossy();
        let haystack = format!("{name} {}", download.url).to_lowercase();
        text.split_whitespace().all(|word| haystack.contains(word))
    };
    all.into_iter().filter(matches).take(limit).collect()
}
pub fn forget_download(id: i64) {
    with(|store| log(store.history.execute("DELETE FROM downloads WHERE id = ?1", [id])));
}
/// Forgets the downloads that ended since a time, in seconds. The files stay.
pub fn forget_downloads_since(time: i64) {
    with(|store| log(store.history.execute("DELETE FROM downloads WHERE time >= ?1", [time])));
}

pub fn host(url: &str) -> String {
    glib::Uri::parse(url, glib::UriFlags::NONE).ok().and_then(|uri| uri.host())
        .map(|host| host.strip_prefix("www.").unwrap_or(&host).to_string())
        .unwrap_or_default()
}

/// The pages of a window, and which of them is shown.
type Pages = (Vec<Page>, u32);

fn pages_to_json((tabs, selected): &Pages) -> Value {
    let tabs: Vec<_> = tabs.iter().map(|page| json!({ "url": page.url, "title": page.title })).collect();
    json!({ "tabs": tabs, "selected": selected })
}
fn pages_from_json(window: &Value) -> Option<Pages> {
    let tabs: Vec<_> = window["tabs"].as_array()?.iter().filter_map(page_from_json).collect();
    (!tabs.is_empty()).then(|| (tabs, window["selected"].as_u64().unwrap_or(0) as u32))
}
pub fn save_session(windows: &[Pages]) {
    write("session.json", &Value::Array(windows.iter().map(pages_to_json).collect()));
}
pub fn last_session() -> Vec<Pages> {
    let Some(Value::Array(windows)) = read("session.json") else { return Vec::new() };
    windows.iter().filter_map(pages_from_json).collect()
}
/// When the last session was saved, in seconds.
pub fn last_session_time() -> i64 {
    let saved = fs::metadata(data_dir().join("session.json")).and_then(|file| file.modified()).ok();
    saved.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |time| time.as_secs() as i64)
}

/// The windows and tabs that were closed, each with the time.
pub fn save_closed(entries: &[(Pages, i64)]) {
    write("closed.json", &Value::Array(entries.iter().map(|(pages, time)| {
        let mut entry = pages_to_json(pages);
        entry["time"] = json!(time);
        entry
    }).collect()));
}
pub fn closed() -> Vec<(Pages, i64)> {
    let Some(Value::Array(entries)) = read("closed.json") else { return Vec::new() };
    entries.iter().filter_map(|entry| Some((pages_from_json(entry)?, entry["time"].as_i64().unwrap_or(0)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_it_cannot_read() {
        let folder = std::env::temp_dir().join(format!("globe-store-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("bookmarks.json");
        assert_eq!(read_file(&path), None);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        for n in 1..=2 {
            fs::write(&path, format!("[{n}, ")).unwrap();
            assert_eq!(read_file(&path), None);
            assert!(!path.exists());
            assert_eq!(fs::read_to_string(folder.join(format!("bookmarks.damaged-{n}.json"))).unwrap(), format!("[{n}, "));
        }
        fs::write(&path, "[1]").unwrap();
        assert_eq!(read_file(&path), Some(json!([1])));
        assert!(path.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
