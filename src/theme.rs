// SPDX-License-Identifier: GPL-3.0-or-later
//! Shows windows in the colors and pictures of a theme that was made for Firefox.
//!
//! Such a theme has the colors of the parts of a window, and often others for the dark. Those are the values that data/style.css
//! uses for the styles of Chrome, Edge and Firefox. What a theme does not say follows from the rest of it, as colors of two themes
//! next to each other could not be read. Its text never gets into the style as it is, only what was understood of it does.
use crate::{app, store, window::Window, xpi};
use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf::PixbufLoader, gio, glib};
use serde_json::{Value, json};
use std::{cell::{Cell, RefCell}, fs, path::{Path, PathBuf}};

/// Files larger than this and pictures with more pixels are left out.
const MOST_OF_PICTURE: usize = 24 << 20;
const MOST_PIXELS: i64 = 40_000_000;
const MOST_PICTURES: usize = 12;
/// Text with less contrast than this cannot be read. Many themes have less than what is recommended, which is up to them.
const LEAST_CONTRAST: f64 = 2.0;

const BLACK: Color = Color { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 };
const WHITE: Color = Color { red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0 };

#[derive(Clone, Copy, Debug, PartialEq)]
struct Color {
    red: f64,
    green: f64,
    blue: f64,
    alpha: f64,
}

impl Color {
    /// Themes have lists of numbers, and any text that CSS takes.
    fn parse(value: &Value) -> Option<Color> {
        if let Some(parts) = value.as_array() {
            let part = |index: usize| parts.get(index).and_then(Value::as_f64);
            let level = |index| part(index).map(|level| (level / 255.0).clamp(0.0, 1.0));
            return Some(Color { red: level(0)?, green: level(1)?, blue: level(2)?, alpha: part(3).unwrap_or(1.0).clamp(0.0, 1.0) });
        }
        Self::parse_text(value.as_str()?)
    }
    fn parse_text(text: &str) -> Option<Color> {
        let text = text.trim().to_ascii_lowercase();
        // GTK only knows the older way to write these, with commas and a name for those with an alpha.
        let text = match text.split_once('(') {
            Some((name, rest)) => {
                let parts: Vec<_> = rest.strip_suffix(')')?.split([',', '/', ' ']).filter(|part| !part.is_empty()).collect();
                let name = name.trim_end_matches('a');
                let mut parts: Vec<_> = parts.into_iter().map(|part| part.trim_end_matches("deg").to_owned()).collect();
                if let Some(share) = parts.get(3).and_then(|part| part.strip_suffix('%')) {
                    parts[3] = (share.parse::<f64>().ok()? / 100.0).to_string();
                }
                if !["rgb", "hsl"].contains(&name) || !(3..=4).contains(&parts.len()) {
                    return None;
                }
                format!("{name}{}({})", if parts.len() == 4 { "a" } else { "" }, parts.join(","))
            }
            None if text == "transparent" => return Some(BLACK.with_alpha(0.0)),
            None => text,
        };
        let color = gdk::RGBA::parse(text).ok()?;
        let level = |level: f32| (level as f64).clamp(0.0, 1.0);
        Some(Color { red: level(color.red()), green: level(color.green()), blue: level(color.blue()), alpha: level(color.alpha()) })
    }

    fn with_alpha(self, alpha: f64) -> Color {
        Color { alpha, ..self }
    }
    /// What is seen when this is in front of something that cannot be seen through.
    fn over(self, back: Color) -> Color {
        let mix = |front: f64, back: f64| front * self.alpha + back * (1.0 - self.alpha);
        Color { red: mix(self.red, back.red), green: mix(self.green, back.green), blue: mix(self.blue, back.blue), alpha: 1.0 }
    }
    fn luminance(self) -> f64 {
        let linear = |level: f64| if level <= 0.04045 { level / 12.92 } else { ((level + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue)
    }
    fn contrast(self, back: Color) -> f64 {
        let (one, other) = (self.over(back).luminance(), back.luminance());
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }
    /// This, or else black or white, if this cannot be read on what is behind it.
    fn readable_on(self, back: Color) -> Color {
        if self.contrast(back) >= LEAST_CONTRAST {
            self
        } else if BLACK.contrast(back) > WHITE.contrast(back) {
            BLACK
        } else {
            WHITE
        }
    }
    fn css(self) -> String {
        let level = |level: f64| (level * 255.0).round() as u8;
        format!("rgba({}, {}, {}, {:.3})", level(self.red), level(self.green), level(self.blue), self.alpha)
    }
}

/// Something behind the tabs and the toolbar.
#[derive(Debug, PartialEq)]
struct Picture {
    image: String,
    repeat: String,
    position: String,
    size: String,
}

/// The text if all of its words are among these, or are lengths where those can be.
fn words(value: &Value, known: &[&str], lengths: bool) -> Option<String> {
    let text = value.as_str()?.to_ascii_lowercase();
    let words: Vec<_> = text.split_whitespace().collect();
    let is_length = |word: &str| word == "0" || ["px", "%"].iter().any(|unit| word.strip_suffix(unit).is_some_and(|number| number.parse::<f64>().is_ok_and(f64::is_finite)));
    ((1..=2).contains(&words.len()) && words.iter().all(|word| known.contains(word) || lengths && is_length(word))).then(|| words.join(" "))
}

/// The parts between commas that are not in brackets.
fn split(text: &str) -> Vec<&str> {
    let (mut depth, mut start, mut parts) = (0, 0, Vec::new());
    for (at, letter) in text.char_indices() {
        match letter {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(text[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

/// A gradient such as {"linear-gradient": "90deg, #fff 0%, #000 100%"}.
fn gradient(value: &Value) -> Option<String> {
    let (kind, text) = value.as_object().filter(|all| all.len() == 1)?.iter().next()?;
    let mut parts = split(text.as_str()?);
    let number = |text: &str, unit: &str| text.strip_suffix(unit).and_then(|number| number.parse::<f64>().ok()).filter(|number| number.is_finite());
    let stop = |part: &str| {
        // The places come after the color, which can have spaces itself.
        let color_end = part.rfind(')').map(|at| at + 1).or_else(|| part.find(' ')).unwrap_or(part.len());
        let color = Color::parse_text(&part[..color_end])?;
        let places = part[color_end..].split_whitespace().map(|place| number(place, "%").map(|number| format!(" {number}%"))).collect::<Option<Vec<_>>>()?;
        (places.len() <= 2).then(|| color.css() + &places.concat())
    };
    let mut all = Vec::new();
    if stop(parts[0]).is_none() {
        let first = parts.remove(0).to_ascii_lowercase();
        let words: Vec<_> = first.split_whitespace().collect();
        let sides = ["left", "right", "top", "bottom"];
        let valid = match kind.trim_start_matches("repeating-") {
            "linear-gradient" => words.len() == 1 && number(words[0], "deg").is_some() || (2..=3).contains(&words.len()) && words[0] == "to" && words[1..].iter().all(|word| sides.contains(word)),
            "radial-gradient" => words.iter().all(|word| ["circle", "ellipse", "at", "center", "closest-side", "farthest-side", "closest-corner", "farthest-corner"].contains(word) || sides.contains(word) || number(word, "%").is_some()),
            _ => false,
        };
        if !valid {
            return None;
        }
        all.push(words.join(" "));
    }
    let stops = parts.into_iter().map(stop).collect::<Option<Vec<_>>>().filter(|stops| stops.len() >= 2)?;
    all.extend(stops);
    ["linear-gradient", "radial-gradient", "repeating-linear-gradient", "repeating-radial-gradient"].contains(&kind.as_str()).then(|| format!("{kind}({})", all.join(", ")))
}

/// What the theme has behind the window, from the front to the back. The names are those of the files in the folder.
fn pictures(theme: &Value, folder: &Path) -> Vec<Picture> {
    let image = |value: &Value| gradient(value).or_else(|| {
        // Only the names that this gave the files itself.
        let name = value.as_str().filter(|name| name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-.".contains(&byte)) && name.ends_with(".png"))?;
        Some(format!("url(\"{}\")", gio::File::for_path(folder.join(name)).uri().replace('\'', "%27")))
    });
    let front = image(&theme["images"]["theme_frame"]).map(|image| Picture { image, repeat: "no-repeat".into(), position: "right top".into(), size: "auto".into() });
    let property = |name: &str, index: usize, known: &[&str], lengths: bool, otherwise: &str| {
        let list = theme["properties"][name].as_array().filter(|list| !list.is_empty());
        list.and_then(|list| words(&list[index % list.len()], known, lengths)).unwrap_or_else(|| otherwise.to_owned())
    };
    let others = theme["images"]["additional_backgrounds"].as_array().into_iter().flatten().enumerate().filter_map(|(index, value)| Some(Picture {
        image: image(value)?,
        repeat: property("additional_backgrounds_tiling", index, &["no-repeat", "repeat", "repeat-x", "repeat-y"], false, "no-repeat"),
        position: property("additional_backgrounds_alignment", index, &["left", "right", "top", "bottom", "center"], false, "right top"),
        size: property("additional_backgrounds_size", index, &["auto", "cover", "contain"], true, "auto"),
    }));
    front.into_iter().chain(others).collect()
}

/// The values for the style, by their names, for one version of a theme.
fn colors(theme: &Value, has_pictures: bool) -> Vec<(&'static str, Color)> {
    let get = |name: &str| Color::parse(&theme["colors"][name]);
    let first = |names: &[&str]| names.iter().find_map(|name| get(name));
    let mut all = Vec::new();

    let frame = first(&["frame"]).filter(|color| color.alpha > 0.0).map_or(WHITE, |color| color.with_alpha(1.0));
    // Nothing is known of the colors of a picture, so the theme has to be right about them.
    let on = |text: Color, back: Color, covers: bool| if has_pictures && !covers { text } else { text.readable_on(back) };
    let frame_text = on(first(&["tab_background_text", "toolbar_text"]).unwrap_or(BLACK), frame, false);
    let inactive = get("frame_inactive").filter(|color| color.alpha > 0.0).map(|color| color.with_alpha(1.0))
        .filter(|color| frame_text.contrast(*color) >= LEAST_CONTRAST).unwrap_or(frame);
    let toolbar = get("toolbar").unwrap_or(WHITE.with_alpha(0.4));
    let bar = toolbar.over(frame);
    let toolbar_covers = toolbar.alpha > 0.7;
    let toolbar_text = on(first(&["toolbar_text", "bookmark_text", "tab_background_text"]).unwrap_or(BLACK), bar, toolbar_covers);
    let icons = on(get("icons").unwrap_or(toolbar_text), bar, toolbar_covers);
    all.extend([
        ("frame-color", frame), ("frame-inactive", if has_pictures { frame } else { inactive }), ("strip-text", frame_text),
        ("toolbar-color", toolbar), ("tab-color", bar), ("toolbar-text", toolbar_text), ("icon-color", icons),
        ("button-hover", get("button_background_hover").unwrap_or(icons.with_alpha(0.12))),
        ("button-active", first(&["button_background_active", "button_background_hover"]).unwrap_or(icons.with_alpha(0.2))),
        ("bar-line", get("toolbar_bottom_separator").unwrap_or(toolbar_text.with_alpha(0.12))),
        ("page-line", get("toolbar_bottom_separator").unwrap_or(toolbar_text.with_alpha(0.12))),
    ]);

    // The tab that is shown must differ from the others.
    let tab = first(&["tab_selected", "toolbar"]).unwrap_or(toolbar);
    let is_seen = if has_pictures { tab.alpha > 0.15 } else { tab.contrast(frame) > 1.04 };
    let tab = if is_seen { tab } else { frame_text.with_alpha(0.2) };
    let tab_text = on(first(&["tab_text", "toolbar_text", "tab_background_text"]).unwrap_or(BLACK), tab.over(frame), tab.alpha > 0.7);
    all.extend([
        ("selected-color", tab), ("title-color", frame_text), ("shown-title-color", tab_text), ("tab-hover", frame_text.with_alpha(0.13)),
        ("line-color", get("tab_background_separator").unwrap_or(frame_text.with_alpha(0.3))),
        ("list-fg", frame_text), ("list-bg", frame_text.with_alpha(0.1)), ("list-hover", frame_text.with_alpha(0.2)),
    ]);

    let field = get("toolbar_field").unwrap_or(WHITE.with_alpha(0.8));
    let field_seen = field.over(bar);
    let field_text = on(get("toolbar_field_text").unwrap_or(BLACK), field_seen, toolbar_covers || field.alpha > 0.7);
    // The list of suggestions has this color as well, so nothing can be seen through it.
    let focus = first(&["toolbar_field_focus", "toolbar_field"]).unwrap_or(WHITE).over(bar);
    let focus_text = first(&["toolbar_field_text_focus", "toolbar_field_text"]).unwrap_or(BLACK).readable_on(focus);
    let row = first(&["toolbar_field_highlight", "popup_highlight"]).unwrap_or(focus_text.with_alpha(0.14)).over(focus);
    let row = if row.contrast(focus) > 1.04 { row } else { focus_text.with_alpha(0.14).over(focus) };
    let row_text = first(&["toolbar_field_highlight_text", "popup_highlight_text"]).unwrap_or(focus_text).readable_on(row);
    all.extend([
        ("field-color", field), ("field-hover", field_text.with_alpha(0.08).over(field_seen)), ("field-text", field_text),
        ("field-line", get("toolbar_field_border").unwrap_or(field_text.with_alpha(0.0))), ("chip-color", field_text.with_alpha(0.1)),
        ("focus-color", focus), ("focus-text", focus_text), ("list-color", focus), ("menu-fg", focus_text),
        ("row-color", row), ("row-text", row_text), ("mark-color", row_text.with_alpha(0.0)), ("list-shade", BLACK.with_alpha(0.3)),
    ]);
    let ring = ["toolbar_field_border_focus", "tab_line"].iter().filter_map(|name| get(name)).find(|color| color.contrast(focus) > 1.5);
    all.push(("ring-color", ring.unwrap_or(focus_text.with_alpha(0.6)).over(focus)));
    let star = first(&["icons_attention", "toolbar_field_border_focus"]).filter(|color| color.contrast(field_seen) >= LEAST_CONTRAST);
    all.push(("star-color", star.unwrap_or(field_text)));

    // Without colors of its own, a menu keeps those of the system.
    if let Some(popup) = get("popup").filter(|color| color.alpha > 0.0).map(|color| color.over(frame)) {
        let text = get("popup_text").unwrap_or(toolbar_text).readable_on(popup);
        let marked = get("popup_highlight").unwrap_or(text.with_alpha(0.12)).over(popup);
        all.extend([
            ("popover-bg-color", popup), ("popover-fg-color", text), ("card-bg", popup), ("card-fg", text),
            ("card-line", get("popup_border").unwrap_or(text.with_alpha(0.15))),
            ("menu-mark", marked), ("menu-mark-text", get("popup_highlight_text").unwrap_or(text).readable_on(marked)),
        ]);
    }
    // So does the page of a new tab.
    if let Some(page) = get("ntp_background").map(|color| color.with_alpha(1.0)) {
        let text = get("ntp_text").unwrap_or(BLACK).readable_on(page);
        let card = get("ntp_card_background").unwrap_or(WHITE.with_alpha(if page.luminance() > 0.4 { 0.7 } else { 0.08 })).over(page);
        all.extend([("start-color", page), ("start-text", text), ("start-card", card), ("start-card-text", text.readable_on(card))]);
    }
    all
}

/// The style for windows that show this version of a theme.
fn css(selector: &str, theme: &Value, folder: &Path) -> String {
    let pictures = pictures(theme, folder);
    let colors = colors(theme, !pictures.is_empty());
    let has = |name: &str| colors.iter().any(|color| color.0 == name);
    let line = |(name, color): &(&str, Color)| format!("  --{name}: {};\n", color.css());
    // These also belong to widgets that are not themed.
    let (popover, window): (Vec<_>, Vec<_>) = colors.iter().partition(|color| color.0.starts_with("popover-"));
    let mut text = format!("{selector} {{\n{}}}\n", window.into_iter().map(line).collect::<String>());
    if !popover.is_empty() {
        text += &format!("{selector} popover {{\n{}}}\n", popover.into_iter().map(line).collect::<String>());
        text += &format!("{selector} popover modelbutton:hover, {selector} popover modelbutton:selected {{ background-color: var(--menu-mark); color: var(--menu-mark-text); }}\n");
    }
    if has("start-color") {
        text += &format!("{selector} .start-page:not(.has-background) {{ background-color: var(--start-color); color: var(--start-text); --card-bg-color: var(--start-card); --card-fg-color: var(--start-card-text); }}\n");
    }
    if !pictures.is_empty() {
        let list = |part: fn(&Picture) -> &str| pictures.iter().map(part).collect::<Vec<_>>().join(", ");
        text += &format!("{selector} toolbarview.browser > .top-bar.raised {{ background-image: {}; background-repeat: {}; background-position: {}; background-size: {}; }}\n",
            list(|picture| &picture.image), list(|picture| &picture.repeat), list(|picture| &picture.position), list(|picture| &picture.size));
    }
    text
}

/// The style for all that the theme in a folder has.
fn style_of(theme: &Value, folder: &Path) -> String {
    // One that is only light or only dark is shown as it is.
    if theme["dark_theme"].is_object() {
        css("window.themed:not(.dark)", &theme["theme"], folder) + &css("window.themed.dark", &theme["dark_theme"], folder)
    } else {
        css("window.themed", &theme["theme"], folder)
    }
}

thread_local! {
    static NAME: RefCell<Option<String>> = const { RefCell::new(None) };
    static PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    /// How often a theme was installed, as only the last time can be undone.
    static ASKED: Cell<u32> = const { Cell::new(0) };
}

fn folder_of_themes() -> PathBuf {
    store::data_dir().join("themes")
}

/// The theme that is in use.
pub fn name() -> Option<String> {
    NAME.with_borrow(Clone::clone)
}
pub fn is_active() -> bool {
    NAME.with_borrow(Option::is_some)
}

/// Shows the theme that the settings name.
fn show() {
    let folder = store::text("theme").filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).map(|id| folder_of_themes().join(id));
    let theme = folder.and_then(|folder| Some((serde_json::from_slice::<Value>(&fs::read(folder.join("theme.json")).ok()?).ok()?, folder)));
    if let Some(before) = PROVIDER.take() {
        gtk::style_context_remove_provider_for_display(&gdk::Display::default().expect("there is a display"), &before);
    }
    NAME.set(theme.as_ref().map(|(theme, _)| theme["name"].as_str().unwrap_or_default().to_owned()));
    if let Some((theme, folder)) = theme {
        let provider = gtk::CssProvider::new();
        provider.connect_parsing_error(|_, _, error| eprintln!("Globe: in the style of the theme: {error}"));
        provider.load_from_string(&style_of(&theme, &folder));
        gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("there is a display"), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        PROVIDER.set(Some(provider));
    }
    app::windows().iter().for_each(Window::lay_out);
}

/// Shows the theme from the last time, and removes those that nothing can go back to any more.
pub fn start() {
    let current = store::text("theme").unwrap_or_default();
    for entry in fs::read_dir(folder_of_themes()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Only the folders that Globe made.
        if name != current && name.bytes().all(|byte| byte.is_ascii_digit()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    show();
}

pub fn remove() {
    store::set("theme", Value::Null);
    show();
}

/// A picture of any kind, as PNG. Of one that moves, this is the first image.
fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    // GTK also reads PNG files that move, which gdk-pixbuf does not. Their size is in the first part.
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let length = |at: usize| bytes.get(at..at + 4).map(|part| part.iter().fold(0, |sum, byte| sum << 8 | *byte as i64));
        if length(16)? * length(20)? > MOST_PIXELS {
            return None;
        }
        return Some(gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok()?.save_to_png_bytes().to_vec());
    }
    let loader = PixbufLoader::new();
    let too_large = std::rc::Rc::new(Cell::new(false));
    loader.connect_size_prepared({ let too_large = too_large.clone(); move |loader, width, height| if width as i64 * height as i64 > MOST_PIXELS {
        too_large.set(true);
        loader.set_size(1, 1);
    } });
    let written = loader.write(bytes);
    // It wants to be closed in any case.
    let closed = loader.close();
    written.and(closed).ok()?;
    loader.pixbuf().filter(|_| !too_large.get())?.save_to_bufferv("png", &[]).ok()
}

/// The name to show, which can be in another file for each language.
fn title(path: &Path, manifest: &Value) -> String {
    let name = manifest["name"].as_str().unwrap_or_default();
    let translated = name.strip_prefix("__MSG_").and_then(|key| key.strip_suffix("__")).and_then(|key| {
        let locale = manifest["default_locale"].as_str().filter(|locale| locale.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)))?;
        let messages = xpi::json(path, &format!("_locales/{locale}/messages.json"))?;
        messages.as_object()?.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).and_then(|(_, message)| message["message"].as_str().map(String::from))
    });
    let name: String = translated.unwrap_or_else(|| name.to_owned()).chars().filter(|letter| !letter.is_control()).take(80).collect();
    if name.trim().is_empty() || name.starts_with("__MSG_") { "Theme".to_owned() } else { name.trim().to_owned() }
}

/// Copies what Globe uses of a theme to a folder. Pictures that cannot be read are left out.
fn copy(path: &Path, manifest: &Value, folder: &Path) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let mut count = 0;
    let mut save = |value: &mut Value| -> std::io::Result<()> {
        if let Some(name) = value.as_str() {
            let name = name.trim_start_matches("./").trim_start_matches('/').to_owned();
            count += 1;
            let picture = (count <= MOST_PICTURES).then(|| xpi::file(path, &name, MOST_OF_PICTURE)).flatten().and_then(|bytes| png(&bytes));
            *value = Value::Null;
            if let Some(picture) = picture {
                let saved = format!("{count}.png");
                fs::write(folder.join(&saved), picture)?;
                *value = json!(saved);
            } else {
                eprintln!("Globe: a picture of the theme cannot be used");
            }
        }
        Ok(())
    };
    let mut theme = json!({ "name": title(path, manifest) });
    for version in ["theme", "dark_theme"] {
        let part = &manifest[version];
        if !part.is_object() {
            continue;
        }
        let mut images = json!({ "theme_frame": part["images"]["theme_frame"], "additional_backgrounds": part["images"]["additional_backgrounds"] });
        save(&mut images["theme_frame"])?;
        for image in images["additional_backgrounds"].as_array_mut().into_iter().flatten() {
            save(image)?;
        }
        theme[version] = json!({ "colors": part["colors"], "properties": part["properties"], "images": images });
    }
    fs::write(folder.join("theme.json"), serde_json::to_vec_pretty(&theme)?)
}

/// Puts a theme to use, with a way back to the one from before.
pub fn install(path: &Path, manifest: &Value) {
    let id = (glib::real_time() / 1000).to_string();
    let folder = folder_of_themes().join(&id);
    if let Err(error) = copy(path, manifest, &folder) {
        let _ = fs::remove_dir_all(&folder);
        return crate::extensions::notice("The Theme Could Not Be Saved", &error.to_string());
    }
    let before = store::text("theme");
    store::set("theme", id);
    show();
    let Some(window) = app::active_window() else { return };
    // It would look as if nothing had happened.
    let title = if !store::style().is_strip() {
        "Themes show in the styles of Chrome, Edge and Firefox".to_owned()
    } else if !window.window.has_css_class("themed") {
        if window.private { "Themes do not show in incognito" } else { "Themes show in wide windows" }.to_owned()
    } else {
        format!("The theme is “{}” now", name().unwrap_or_default())
    };
    let toast = adw::Toast::builder().title(title).use_markup(false).button_label("Undo").priority(adw::ToastPriority::High).timeout(15).build();
    let asked = ASKED.get() + 1;
    ASKED.set(asked);
    toast.connect_button_clicked(move |_| if ASKED.get() == asked {
        store::set("theme", before.clone());
        show();
    });
    window.toasts.add_toast(toast);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(value: Value) -> Option<String> {
        Color::parse(&value).map(Color::css)
    }

    #[test]
    fn reads_colors() {
        for value in [json!([255, 0, 51]), json!("#ff0033"), json!("#f03"), json!("rgb(255, 0, 51)"), json!("rgb(255 0 51)"), json!("hsl(348, 100%, 50%)"), json!("hsla(348deg 100% 50% / 100%)")] {
            assert_eq!(color(value.clone()).as_deref(), Some("rgba(255, 0, 51, 1.000)"), "{value}");
        }
        assert_eq!(color(json!([0, 0, 0, 0.4])).as_deref(), Some("rgba(0, 0, 0, 0.400)"));
        assert_eq!(color(json!("rgba(0,0,0,.4)")).as_deref(), Some("rgba(0, 0, 0, 0.400)"));
        assert_eq!(color(json!("transparent")).map(|text| text.ends_with("0.000)")), Some(true));
        for value in [json!(null), json!([1, 2]), json!("red; } * { color: red"), json!("rgb(1,2,3"), json!("var(--x)"), json!({})] {
            assert_eq!(color(value.clone()), None, "{value}");
        }
    }

    #[test]
    fn reads_gradients() {
        assert_eq!(gradient(&json!({ "linear-gradient": "90deg, #fff 0%, rgba(0, 0, 0, 0.5) 60%, black" })).as_deref(),
            Some("linear-gradient(90deg, rgba(255, 255, 255, 1.000) 0%, rgba(0, 0, 0, 0.500) 60%, rgba(0, 0, 0, 1.000))"));
        assert!(gradient(&json!({ "radial-gradient": "circle at top left, red, blue" })).is_some());
        assert!(gradient(&json!({ "linear-gradient": "to right, red, blue" })).is_some());
        for text in ["", "red", "90deg", "90deg, red", "red, blue); } * { color: red", "url(x), red, blue", ")(, red, blue", "é, ü, )"] {
            assert_eq!(gradient(&json!({ "linear-gradient": text })), None, "{text}");
        }
        assert_eq!(gradient(&json!({ "url": "red, blue" })), None);
    }

    #[test]
    fn keeps_text_readable() {
        let theme = json!({ "colors": { "frame": "#111", "tab_background_text": "#222", "toolbar": "white", "toolbar_text": "white", "popup": "black", "popup_text": "black" } });
        let all = colors(&theme, false);
        let get = |name: &str| all.iter().find(|color| color.0 == name).unwrap().1;
        assert_eq!((get("strip-text"), get("toolbar-text"), get("popover-fg-color")), (WHITE, BLACK, WHITE));
        // Whatever is missing, the names are the same, so that nothing is left from the style without a theme.
        let bare = colors(&json!({}), false);
        assert!(bare.iter().all(|color| all.iter().any(|other| other.0 == color.0)));
    }

    #[test]
    fn takes_only_known_words() {
        let theme = json!({
            "images": { "theme_frame": "../../x.png", "additional_backgrounds": ["1.png", "a\"b.png", { "linear-gradient": "red, blue" }] },
            "properties": { "additional_backgrounds_alignment": ["left bottom"], "additional_backgrounds_tiling": ["repeat; }"], "additional_backgrounds_size": ["50% auto"] },
        });
        let all = pictures(&theme, Path::new("/tmp/a \"b"));
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], Picture { image: "url(\"file:///tmp/a%20%22b/1.png\")".into(), repeat: "no-repeat".into(), position: "left bottom".into(), size: "50% auto".into() });
    }

    /// With the folder of manifests in GLOBE_THEMES, this tells what is not understood in them.
    #[test]
    fn understands_real_themes() {
        let Some(folder) = std::env::var_os("GLOBE_THEMES") else { return };
        let mut unknown = Vec::new();
        for entry in fs::read_dir(folder).unwrap().flatten().filter(|entry| entry.path().extension().is_some_and(|name| name == "xpi")) {
            let path = entry.path();
            let Some(manifest) = xpi::theme(&path) else { unknown.push(format!("{path:?} is no theme")); continue };
            println!("{}", title(&path, &manifest));
            for version in ["theme", "dark_theme"] {
                for (name, value) in manifest[version]["colors"].as_object().into_iter().flatten() {
                    if !value.is_null() && Color::parse(value).is_none() { unknown.push(format!("{path:?} {name}: {value}")); }
                }
                for value in manifest[version]["images"]["additional_backgrounds"].as_array().into_iter().flatten() {
                    if value.is_object() && gradient(value).is_none() { unknown.push(format!("{path:?}: {value}")); }
                }
            }
        }
        assert!(unknown.is_empty(), "{unknown:#?}");
    }
}
