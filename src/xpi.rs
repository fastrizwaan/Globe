// SPDX-License-Identifier: GPL-3.0-or-later
//! Looks into the file of an extension or a theme, which is a ZIP archive.
//!
//! The file can come from anywhere, so nothing that it says about itself is relied on.
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::{fs::File, io::{Read, Seek, SeekFrom}, path::Path};

const MOST_OF_LIST: usize = 8 << 20;
const MOST_OF_MANIFEST: usize = 1 << 20;

/// The manifest, if this is a theme for the browser window, and nothing else.
pub fn theme(path: &Path) -> Option<Value> {
    json(path, "manifest.json").filter(|manifest| manifest["theme"].is_object()
        && ["background", "content_scripts", "action", "browser_action", "page_action"].iter().all(|key| manifest[key].is_null()))
}

/// A file with JSON in the archive.
pub fn json(path: &Path, name: &str) -> Option<Value> {
    let text = file(path, name, MOST_OF_MANIFEST)?;
    serde_json::from_slice(text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text)).ok()
}

/// A file in the archive, unless it is larger than this.
pub fn file(path: &Path, name: &str, most: usize) -> Option<Vec<u8>> {
    entry(File::open(path).ok()?, name, most)
}

fn number(bytes: &[u8], at: usize, length: usize) -> Option<usize> {
    Some(bytes.get(at..at.checked_add(length)?)?.iter().rev().fold(0, |sum, byte| sum << 8 | *byte as usize))
}

fn read(file: &mut (impl Read + Seek), at: usize, length: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at as u64)).ok()?;
    let mut bytes = Vec::new();
    file.take(length as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() == length).then_some(bytes)
}

fn entry(mut file: impl Read + Seek, name: &str, most: usize) -> Option<Vec<u8>> {
    // The end of the archive says where the list of its files is. Only a comment can follow it.
    let size = file.seek(SeekFrom::End(0)).ok()? as usize;
    let tail = size.min(22 + 0xffff);
    let tail = read(&mut file, size - tail, tail)?;
    let end = tail.windows(4).rposition(|bytes| bytes == b"PK\x05\x06")?;
    let (length, start) = (number(&tail, end + 12, 4)?, number(&tail, end + 16, 4)?);
    let list = read(&mut file, start, Some(length).filter(|length| *length <= MOST_OF_LIST)?)?;
    let mut entry = 0;
    while list.get(entry..entry + 4)? == b"PK\x01\x02" {
        let name_length = number(&list, entry + 28, 2)?;
        if list.get(entry + 46..entry + 46 + name_length)? == name.as_bytes() {
            let (method, length, at) = (number(&list, entry + 10, 2)?, number(&list, entry + 20, 4)?, number(&list, entry + 42, 4)?);
            let header = read(&mut file, at, 30)?;
            let start = at + 30 + number(&header, 26, 2)? + number(&header, 28, 2)?;
            let bytes = read(&mut file, start, Some(length).filter(|length| *length <= most)?)?;
            return match method { 0 => Some(bytes), 8 => inflated(bytes, most), _ => None };
        }
        entry += 46 + name_length + number(&list, entry + 30, 2)? + number(&list, entry + 32, 2)?;
    }
    None
}

fn inflated(bytes: Vec<u8>, most: usize) -> Option<Vec<u8>> {
    let source = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    let stream = gio::ConverterInputStream::new(&source, &gio::ZlibDecompressor::new(gio::ZlibCompressorFormat::Raw));
    let mut text = Vec::new();
    loop {
        let part = stream.read_bytes(1 << 16, gio::Cancellable::NONE).ok()?;
        if part.is_empty() {
            return Some(text);
        }
        text.extend_from_slice(&part);
        if text.len() > most {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    fn manifest(file: &[u8]) -> Option<Vec<u8>> {
        super::entry(Cursor::new(file), "manifest.json", 100)
    }

    /// An archive with these files, as they are.
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut all, mut list) = (Vec::new(), Vec::new());
        for (name, text) in files {
            let at = all.len() as u32;
            let sizes = [text.len() as u32, text.len() as u32].map(u32::to_le_bytes).concat();
            let name_length = (name.len() as u16).to_le_bytes();
            all.extend([&b"PK\x03\x04"[..], &[0; 14], &sizes, &name_length, &[0; 2], name.as_bytes(), text].concat());
            list.extend([&b"PK\x01\x02"[..], &[0; 16], &sizes, &name_length, &[0; 12], &at.to_le_bytes(), name.as_bytes()].concat());
        }
        let (at, length) = (all.len() as u32, list.len() as u32);
        all.extend(list);
        all.extend([&b"PK\x05\x06"[..], &[0; 8], &length.to_le_bytes(), &at.to_le_bytes(), &[0; 2]].concat());
        all
    }

    #[test]
    fn finds_the_manifest() {
        let file = archive(&[("icon.svg", b"<svg/>"), ("manifest.json", b"{\"theme\": {}}")]);
        assert_eq!(manifest(&file).as_deref(), Some(&b"{\"theme\": {}}"[..]));
        assert_eq!(manifest(&archive(&[("icon.svg", b"")])), None);
        assert_eq!(manifest(&archive(&[("manifest.json", &[b' '; 101])])), None);
    }

    #[test]
    fn takes_any_file() {
        let file = archive(&[("a", b"b"), ("manifest.json", b"{}")]);
        for index in 0..file.len() {
            manifest(&file[..index]);
            let mut changed = file.clone();
            changed[index] = 0xff;
            manifest(&changed);
        }
    }
}
