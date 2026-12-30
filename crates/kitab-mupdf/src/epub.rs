// SPDX-License-Identifier: AGPL-3.0-or-later

//! What an EPUB's package document says that MuPDF doesn't act on: fixed
//! layout (`rendition:layout pre-paginated`) with its viewport, and the page
//! progression direction (right to left for Arabic, Hebrew, manga).
//!
//! Kitab's small ZIP reader ([`crate::zip`]) reads only
//! `META-INF/container.xml`, the OPF and, only for fixed layout, the spine documents
//! that can declare their own page boxes. Each ZIP read is bounded: the file is hostile (AGENTS.md rule 8).
//! roxmltree is already in kitab.exe through GPUI.

use crate::zip::Zip;
use std::path::Path;

/// Facts from the package document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EpubMeta {
    pub fixed_layout: bool,
    /// The fixed-layout viewport in CSS pixels, from the OPF or the first page.
    pub viewport: Option<(f32, f32)>,
    /// Distinct fixed-layout spine viewports in reading order. Empty for a
    /// reflowable book or a book whose pages already share the default.
    pub spine_viewports: Vec<(f32, f32)>,
    pub right_to_left: bool,
    pub spine_items: usize,
}

/// The most an entry we read may hold, packed or unpacked.
const MAX_ENTRY: u64 = 8 << 20;

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `width=600, height=800` (an OPF `rendition:viewport` or an XHTML viewport meta).
pub fn parse_viewport(s: &str) -> Option<(f32, f32)> {
    let mut w = None;
    let mut h = None;
    for part in s.split([',', ';']) {
        let (k, v) = part.split_once('=')?;
        let v: f32 = v.trim().trim_end_matches("px").parse().ok()?;
        match k.trim() {
            "width" => w = Some(v),
            "height" => h = Some(v),
            _ => {}
        }
    }
    let (w, h) = (w?, h?);
    let ok = |v: f32| v.is_finite() && (50.0..=10_000.0).contains(&v);
    (ok(w) && ok(h)).then_some((w, h))
}

/// The `content` of `<meta name="viewport" …>` in an XHTML page.
fn viewport_meta(xhtml: &str) -> Option<(f32, f32)> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    if let Ok(page) = roxmltree::Document::parse_with_options(xhtml, options) {
        let meta = page
            .descendants()
            .find(|n| n.tag_name().name() == "meta" && n.attribute("name") == Some("viewport"))?;
        return parse_viewport(meta.attribute("content")?);
    }
    // Not well-formed XHTML: look for the usual spelling in the text.
    let at = xhtml.find("name=\"viewport\"")?;
    let tag_start = xhtml[..at].rfind('<')?;
    let tag_end = at + xhtml[at..].find('>')?;
    let tag = &xhtml[tag_start..tag_end];
    let c = tag.find("content=\"")? + "content=\"".len();
    let end = tag[c..].find('"')?;
    parse_viewport(&tag[c..c + end])
}

/// A manifest href is a URL; a ZIP entry is not. Drop any fragment or query,
/// decode once, and resolve the archive member relative to the package.
fn spine_entry(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?;
    let name = percent_encoding::percent_decode_str(href)
        .decode_utf8()
        .ok()?;
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    if name.starts_with('/') || name.is_empty() {
        return None;
    }
    for part in name.split('/') {
        match part {
            "." | "" => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Read the package document's facts. `None` when the file isn't a readable EPUB.
pub fn read(path: &Path) -> Option<EpubMeta> {
    read_zip(Zip::open_path(path)?)
}

/// [`read`] from an EPUB already loaded in memory.
pub fn read_bytes(bytes: &[u8]) -> Option<EpubMeta> {
    read_zip(Zip::new(std::io::Cursor::new(bytes))?)
}

fn read_zip<R: std::io::Read + std::io::Seek>(mut zip: Zip<R>) -> Option<EpubMeta> {
    let container = text(zip.read("META-INF/container.xml", MAX_ENTRY)?);
    let container = roxmltree::Document::parse(&container).ok()?;
    let opf_path = container
        .descendants()
        .find(|n| n.has_tag_name("rootfile") || n.tag_name().name() == "rootfile")?
        .attribute("full-path")?
        .to_string();
    let opf_text = text(zip.read(&opf_path, MAX_ENTRY)?);
    let opf = roxmltree::Document::parse(&opf_text).ok()?;
    let mut meta = EpubMeta::default();
    let mut opf_viewport = None;
    for n in opf.descendants().filter(|n| n.tag_name().name() == "meta") {
        let value = n.text().unwrap_or("").trim();
        match n.attribute("property") {
            Some("rendition:layout") => meta.fixed_layout = value == "pre-paginated",
            Some("rendition:viewport") => opf_viewport = parse_viewport(value),
            _ => {}
        }
    }
    let spine = opf.descendants().find(|n| n.tag_name().name() == "spine")?;
    meta.right_to_left = spine.attribute("page-progression-direction") == Some("rtl");
    let refs: Vec<&str> = spine
        .children()
        .filter(|n| n.tag_name().name() == "itemref")
        .filter_map(|n| n.attribute("idref"))
        .collect();
    meta.spine_items = refs.len();
    if meta.fixed_layout {
        use std::collections::HashMap;
        let hrefs: HashMap<_, _> = opf
            .descendants()
            .filter(|n| n.tag_name().name() == "item")
            .filter_map(|n| Some((n.attribute("id")?, n.attribute("href")?)))
            .collect();
        // Don't search the whole manifest or ZIP directory for every page.
        let entries: HashMap<_, _> = zip
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.name.clone(), i))
            .collect();
        let base = opf_path.rsplit_once('/').map_or("", |(b, _)| b);
        let pages: Vec<_> = refs
            .iter()
            .map(|id| {
                let href = hrefs.get(id)?;
                let path = spine_entry(base, href)?;
                viewport_meta(&text(zip.read_at(*entries.get(&path)?, MAX_ENTRY)?))
            })
            .collect();
        meta.viewport = opf_viewport.or_else(|| pages.first().copied().flatten());
        let fallback = meta.viewport.unwrap_or((600.0, 800.0));
        if pages.iter().any(|v| v.unwrap_or(fallback) != fallback) {
            meta.spine_viewports = pages.into_iter().map(|v| v.unwrap_or(fallback)).collect();
        }
    }
    Some(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewports_parse_and_bad_ones_do_not() {
        assert_eq!(
            parse_viewport("width=600, height=800"),
            Some((600.0, 800.0))
        );
        assert_eq!(
            parse_viewport("height=1200;width=900px"),
            Some((900.0, 1200.0))
        );
        assert_eq!(parse_viewport("width=0, height=800"), None);
        assert_eq!(parse_viewport("width=NaN, height=800"), None);
        assert_eq!(parse_viewport("device-width"), None);
        assert_eq!(
            viewport_meta(
                r#"<head><meta name="viewport" content="width=600, height=800"/></head>"#
            ),
            Some((600.0, 800.0))
        );
        assert_eq!(
            viewport_meta(
                "<!DOCTYPE html><html><head><meta content='width=900, height=500' \
                 name='viewport'/></head></html>"
            ),
            Some((900.0, 500.0))
        );
        // Broken XHTML still gives its viewport.
        assert_eq!(
            viewport_meta(r#"<br><meta name="viewport" content="width=600, height=800">"#),
            Some((600.0, 800.0))
        );
    }

    #[test]
    fn not_a_zip_is_none() {
        let dir = std::env::temp_dir().join(format!("kitab-epub-meta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let p = dir.join("x.epub");
        std::fs::write(&p, b"This is not a zip archive.\n").expect("write");
        assert_eq!(read(&p), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
