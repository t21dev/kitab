// SPDX-License-Identifier: AGPL-3.0-or-later

//! The few raw MuPDF calls the safe `mupdf` crate does not offer.
//!
//! The crate keeps its `fz_context` and `fz_document` pointers `pub(crate)`.
//! It derives `Debug` for both wrappers, which prints exactly
//! `Context { inner: 0xâ€¦ }` and `Document { inner: 0xâ€¦ }`. We read the pointer
//! back from that output, strictly: anything else (a crate upgrade that changes
//! the struct) parses to `None` and the caller falls back to a safe default.
//! `debug_format_is_understood` in the tests fails loudly if that happens.
//!
//! Only functions that cannot throw (no `fz_try` needed), or mupdf-sys's
//! `mupdf_*` wrappers that catch and return the error, are called here: a
//! MuPDF exception would `longjmp` across Rust frames.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::{Arc, Once};

use mupdf::document::Location;
use mupdf::link::LinkDestination;
use mupdf::{Context, Document, Outline};
use mupdf_sys::{
    FZ_ERROR_UNSUPPORTED, fz_archive, fz_context, fz_count_chapter_pages, fz_count_chapters,
    fz_document, fz_document_handler, fz_document_recognize_state_free_fn, fz_drop_outline,
    fz_drop_stream, fz_has_permission, fz_is_external_link, fz_new_stream,
    fz_open_document_with_stream, fz_outline, fz_permission, fz_register_document_handler,
    fz_shrink_store, fz_stream, fz_throw, mupdf_drop_error, mupdf_error_t, mupdf_load_outline,
    mupdf_resolve_link_dest, pdf_specifics, pdf_was_repaired,
};

/// Parse `"<name> { inner: 0x<hex> }"` into the pointer value.
fn parse_inner(debug: &str, name: &str) -> Option<usize> {
    let rest = debug.strip_prefix(name)?.strip_prefix(" { inner: 0x")?;
    let hex = rest.strip_suffix(" }")?;
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = usize::from_str_radix(hex, 16).ok()?;
    (value != 0).then_some(value)
}

/// This thread's MuPDF context (the crate's thread-local clone of the base context).
pub(crate) fn context_ptr() -> Option<*mut fz_context> {
    let ctx = Context::get();
    parse_inner(&format!("{ctx:?}"), "Context").map(|p| p as *mut fz_context)
}

/// A cookie's `fz_cookie` address, to abort its render from another thread
/// (`abort.rs`).
pub(crate) fn cookie_addr(cookie: &mupdf::Cookie) -> Option<usize> {
    parse_inner(&format!("{cookie:?}"), "Cookie")
}

fn document_ptr(doc: &Document) -> Option<*mut fz_document> {
    parse_inner(&format!("{doc:?}"), "Document").map(|p| p as *mut fz_document)
}

unsafe extern "C" {
    fn kitab_epub_set_spine_sizes(
        ctx: *mut fz_context,
        doc: *mut fz_document,
        sizes: *const [f32; 2],
        len: usize,
    ) -> i32;
    fn kitab_epub_get_page_sizes(doc: *mut fz_document, out: *mut [f32; 2], len: usize) -> i32;
}

/// Set one page box per spine item. A book the native engine couldn't map
/// one-to-one stays on its ordinary fallback layout.
pub(crate) fn set_spine_sizes(doc: &mut Document, sizes: &[[f32; 2]]) {
    if let (Some(ctx), Some(raw)) = (context_ptr(), document_ptr(doc)) {
        // SAFETY: both pointers stay live for the call. C checks the document
        // type and chapter count before copying the borrowed slice; no throws.
        unsafe {
            kitab_epub_set_spine_sizes(ctx, raw, sizes.as_ptr(), sizes.len());
        }
    }
}

/// Bounds actually used by the renderer for a mixed fixed-layout book.
pub(crate) fn fixed_page_sizes(doc: &Document, pages: usize) -> Option<Vec<kitab_core::SizePt>> {
    let raw = document_ptr(doc)?;
    let mut boxes = vec![[0.0; 2]; pages];
    // SAFETY: the live document is borrowed, out owns pages initialized
    // pairs, and C only copies cached values after checking the length.
    let ok = unsafe { kitab_epub_get_page_sizes(raw, boxes.as_mut_ptr(), pages) };
    (ok != 0).then(|| {
        boxes
            .into_iter()
            .map(|[w, h]| kitab_core::SizePt { w, h })
            .collect()
    })
}

/// What the document allows, by MuPDF's own rules (an owner-password unlock
/// grants everything). `None` if the pointers could not be read.
pub(crate) fn permissions(doc: &Document) -> Option<kitab_core::Permissions> {
    let ctx = context_ptr()?;
    let raw = document_ptr(doc)?;
    let has = |p: fz_permission| {
        // SAFETY: `ctx` is this thread's live context, `raw` is the live document
        // borrowed through `doc` for the whole call, and `fz_has_permission` only
        // reads the security handler's flags; it never throws.
        unsafe { fz_has_permission(ctx, raw, p) != 0 }
    };
    Some(kitab_core::Permissions {
        print: has(mupdf_sys::FZ_PERMISSION_PRINT),
        copy: has(mupdf_sys::FZ_PERMISSION_COPY),
        annotate: has(mupdf_sys::FZ_PERMISSION_ANNOTATE),
        fill_forms: has(mupdf_sys::FZ_PERMISSION_FORM),
        modify: has(mupdf_sys::FZ_PERMISSION_EDIT),
        assemble: has(mupdf_sys::FZ_PERMISSION_ASSEMBLE),
    })
}

/// Whether MuPDF had to repair the file's cross-reference table to open it.
pub(crate) fn was_repaired(doc: &Document) -> Option<bool> {
    let ctx = context_ptr()?;
    let raw = document_ptr(doc)?;
    // SAFETY: as above; `pdf_specifics` returns the same object viewed as a
    // `pdf_document`, or null for other formats, and does not throw.
    let pdf = unsafe { pdf_specifics(ctx, raw) };
    if pdf.is_null() {
        return Some(false);
    }
    // SAFETY: `pdf` is non-null and owned by `doc`; `pdf_was_repaired` reads one field.
    Some(unsafe { pdf_was_repaired(ctx, pdf) } != 0)
}

/// Evict MuPDF's resource store (fonts, images, decoded objects) down to
/// `percent` % of its maximum. The store is shared by every context cloned
/// from the base one, so one call covers all workers. Returns false if the
/// context pointer could not be read.
pub(crate) fn shrink_store(percent: u32) -> bool {
    let Some(ctx) = context_ptr() else {
        return false;
    };
    // SAFETY: `ctx` is this thread's live context. `fz_shrink_store` takes the
    // store's own lock, drops unreferenced items and never throws.
    unsafe { fz_shrink_store(ctx, percent.min(100)) };
    true
}

/// How many pages each chapter of a document has, in order. Only EPUB has
/// more than one chapter. `None` if the pointers could not be read.
///
/// Call it only straight after the page count was taken at the document's
/// current layout. Counting lays every chapter out and MuPDF keeps each
/// chapter's count, so these calls just read the counts back: they lay
/// nothing out and allocate nothing, so they can't throw. (The `mupdf`
/// crate's own link code calls `fz_page_number_from_location`, which rests on
/// the same.)
pub(crate) fn chapter_pages(doc: &Document) -> Option<Vec<u32>> {
    let ctx = context_ptr()?;
    let raw = document_ptr(doc)?;
    // SAFETY: `ctx` is this thread's live context and `raw` the live document
    // borrowed through `doc`; after the count, neither call throws (above).
    let chapters = unsafe { fz_count_chapters(ctx, raw) };
    let mut pages = Vec::with_capacity(usize::try_from(chapters).ok()?);
    for chapter in 0..chapters {
        // SAFETY: as above.
        let n = unsafe { fz_count_chapter_pages(ctx, raw, chapter) };
        pages.push(u32::try_from(n).ok()?);
    }
    Some(pages)
}

/// The document's outline, with each entry's page number from `page_of`
/// (chapter, page in the chapter). `Document::outlines` asks MuPDF for each
/// entry's page number instead, which walks every chapter before it, and
/// MuPDF finds each chapter by walking its chapter list from the start: on an
/// EPUB of 7,500 chapters that took hours.
///
/// Keeps the first `budget` entries (depth first) down to `max_depth` levels
/// below the top. `None` if the pointers could not be read or MuPDF could not
/// load the outline.
pub(crate) fn outline(
    doc: &Document,
    page_of: &dyn Fn(u32, u32) -> Option<u32>,
    budget: usize,
    max_depth: usize,
) -> Option<Vec<Outline>> {
    let ctx = context_ptr()?;
    let raw = document_ptr(doc)?;
    let mut err: *mut mupdf_error_t = null_mut();
    // SAFETY: as in `chapter_pages`; the wrapper catches and reports through `err`.
    let head = unsafe { mupdf_load_outline(ctx, raw, &raw mut err) };
    if !err.is_null() {
        // SAFETY: dropping what the wrapper made.
        unsafe { mupdf_drop_error(err) };
        return None;
    }
    let walk = OutlineWalk {
        ctx,
        doc: raw,
        page_of,
        max_depth,
    };
    let mut budget = budget;
    // SAFETY: `head` is null or the outline MuPDF just handed us, which we own
    // until `fz_drop_outline` (which only frees, and never throws).
    unsafe {
        let items = walk.items(head, 0, &mut budget);
        fz_drop_outline(ctx, head);
        Some(items)
    }
}

struct OutlineWalk<'a> {
    ctx: *mut fz_context,
    doc: *mut fz_document,
    page_of: &'a dyn Fn(u32, u32) -> Option<u32>,
    max_depth: usize,
}

impl OutlineWalk<'_> {
    /// The entries from `node` on, and their children.
    ///
    /// # Safety
    /// `node` is null or a live outline node from `mupdf_load_outline` on `self.doc`.
    unsafe fn items(
        &self,
        mut node: *mut fz_outline,
        depth: usize,
        budget: &mut usize,
    ) -> Vec<Outline> {
        let mut out = Vec::new();
        while !node.is_null() && *budget > 0 {
            *budget -= 1;
            // SAFETY: `node` is live (the caller's promise, then MuPDF's `next`
            // and `down` links); its strings are null or NUL-terminated.
            unsafe {
                let text = |p: *mut std::ffi::c_char| {
                    (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
                };
                let uri = (*node).uri;
                let dest = if uri.is_null() { None } else { self.dest(uri) };
                let down = (*node).down;
                let down = if depth < self.max_depth && !down.is_null() {
                    self.items(down, depth + 1, budget)
                } else {
                    Vec::new()
                };
                out.push(Outline {
                    title: text((*node).title).unwrap_or_default(),
                    uri: text(uri),
                    dest,
                    down,
                });
                node = (*node).next;
            }
        }
        out
    }

    /// Where an entry's link goes inside the document, if it does.
    ///
    /// # Safety
    /// `uri` is a live NUL-terminated string.
    unsafe fn dest(&self, uri: *const std::ffi::c_char) -> Option<LinkDestination> {
        // SAFETY: a string test; it never throws.
        if unsafe { fz_is_external_link(self.ctx, uri) } != 0 {
            return None;
        }
        let mut err: *mut mupdf_error_t = null_mut();
        // SAFETY: the wrapper catches and reports through `err`.
        let d = unsafe { mupdf_resolve_link_dest(self.ctx, self.doc, uri, &raw mut err) };
        if !err.is_null() {
            // SAFETY: dropping what the wrapper made.
            unsafe { mupdf_drop_error(err) };
            return None;
        }
        let chapter = u32::try_from(d.loc.chapter).ok()?;
        let page_in_chapter = u32::try_from(d.loc.page).ok()?;
        Some(LinkDestination {
            loc: Location {
                chapter,
                page_in_chapter,
                page_number: (self.page_of)(chapter, page_in_chapter)?,
            },
            kind: d.into(),
        })
    }
}

/// A character's Unicode script (`UCDN_SCRIPT_*`), from MuPDF's own table.
pub(crate) fn script_of(c: char) -> u32 {
    // SAFETY: `ucdn_get_script` is a pure table lookup on a code point: no
    // context, no allocation, it never throws.
    unsafe { mupdf_sys::ucdn_get_script(c as u32) as u32 }
}

/// Mark `obj` clean, so MuPDF doesn't take a change Kitab made to it (an
/// appearance it drew itself, `script_ap.rs`) as a reason to draw the
/// annotation again. False if the pointers could not be read.
pub(crate) fn clean_obj(obj: &mupdf::pdf::PdfObject) -> bool {
    let (Some(ctx), Some(raw)) = (context_ptr(), parse_inner(&format!("{obj:?}"), "PdfObject"))
    else {
        return false;
    };
    // SAFETY: `ctx` is this thread's live context and `raw` the live object
    // borrowed through `obj`; `pdf_clean_obj` clears one flag and never throws.
    unsafe { mupdf_sys::pdf_clean_obj(ctx, raw as *mut mupdf_sys::pdf_obj) };
    true
}

// ─── zero-copy shared-bytes document opening ────────────────────────────

#[allow(clippy::unnecessary_cast)]
const UNSUPPORTED: c_int = FZ_ERROR_UNSUPPORTED as c_int;

/// Private MIME type recognized only while [`open_shared_bytes`] is active.
const SHARED_MAGIC: &CStr = c"application/x-kitab-shared-bytes";

struct PendingShared {
    bytes: Arc<Vec<u8>>,
    magic: CString,
}

thread_local! {
    static PENDING_SHARED: RefCell<Option<PendingShared>> = const { RefCell::new(None) };
    static PENDING_ARMED: Cell<bool> = const { Cell::new(false) };
    static PENDING_STREAM: Cell<*mut fz_stream> = const { Cell::new(null_mut()) };
}

/// Register the shared-bytes MuPDF handler once. Call before any worker opens
/// a document (MuPDF's handler list is shared and unlocked).
pub(crate) fn register_shared_bytes() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let names: &'static mut [*const c_char; 2] =
            Box::leak(Box::new([SHARED_MAGIC.as_ptr(), std::ptr::null()]));
        let types: &'static mut [*const c_char; 2] =
            Box::leak(Box::new([SHARED_MAGIC.as_ptr(), std::ptr::null()]));
        let handler: &'static fz_document_handler = Box::leak(Box::new(fz_document_handler {
            recognize: None,
            open: Some(open_shared),
            extensions: names.as_mut_ptr(),
            mimetypes: types.as_mut_ptr(),
            recognize_content: Some(recognize_shared),
            wants_dir: 0,
            wants_file: 0,
            fin: None,
        }));
        if let Some(ctx) = context_ptr() {
            // SAFETY: valid context; the leaked handler lives for the process.
            unsafe { fz_register_document_handler(ctx, handler) };
        }
    });
}

/// Open a MuPDF [`Document`] directly over `bytes` without copying the buffer.
/// The underlying `fz_stream` owns a clone of `bytes` until MuPDF drops it.
pub(crate) fn open_shared_bytes(
    bytes: Arc<Vec<u8>>,
    magic: &str,
) -> Result<Document, mupdf::Error> {
    register_shared_bytes();
    let c_magic = CString::new(magic)?;
    PENDING_SHARED.with(|p| {
        *p.borrow_mut() = Some(PendingShared {
            bytes,
            magic: c_magic,
        });
    });
    PENDING_STREAM.with(|s| s.set(null_mut()));
    PENDING_ARMED.with(|a| a.set(true));
    let result = Document::from_bytes(&[], SHARED_MAGIC.to_str().unwrap_or_default());
    PENDING_ARMED.with(|a| a.set(false));
    let stm = PENDING_STREAM.with(|s| s.replace(null_mut()));
    if !stm.is_null()
        && let Some(ctx) = context_ptr()
    {
        // SAFETY: `stm` was created by `fz_new_stream` on this thread; if
        // opening succeeded, the document called `fz_keep_stream`, and if it
        // failed this drops the sole reference and frees the `Arc`.
        unsafe { fz_drop_stream(ctx, stm) };
    }
    PENDING_SHARED.with(|p| p.borrow_mut().take());
    result
}

unsafe extern "C" fn recognize_shared(
    _ctx: *mut fz_context,
    _handler: *const fz_document_handler,
    _stream: *mut fz_stream,
    _dir: *mut fz_archive,
    _state: *mut *mut c_void,
    _free: *mut fz_document_recognize_state_free_fn,
) -> c_int {
    if PENDING_ARMED.with(Cell::get) {
        100
    } else {
        0
    }
}

unsafe extern "C" fn open_shared(
    ctx: *mut fz_context,
    _handler: *const fz_document_handler,
    _stream: *mut fz_stream,
    _accel: *mut fz_stream,
    _dir: *mut fz_archive,
    _state: *mut c_void,
) -> *mut fz_document {
    PENDING_ARMED.with(|a| a.set(false));
    let payload = PENDING_SHARED.with(|p| {
        let borrow = p.borrow();
        let pending = borrow.as_ref()?;
        let ptr = pending.bytes.as_ptr();
        let len = pending.bytes.len();
        let magic = pending.magic.as_ptr();
        let state = Box::into_raw(Box::new(Arc::clone(&pending.bytes))).cast::<c_void>();
        Some((ptr, len, magic, state))
    });
    let Some((ptr, len, magic, state)) = payload else {
        // SAFETY: inside MuPDF's open, which catches; no Drop values alive.
        unsafe { fz_throw(ctx, UNSUPPORTED, c"no shared bytes to open".as_ptr()) }
    };
    // SAFETY: `fz_new_stream` calls `drop_shared(ctx, state)` on OOM.
    // `ptr..ptr+len` stays valid for the lifetime of the `Arc` in `state`,
    // `magic` stays valid in `PENDING_SHARED` until `open_shared_bytes`
    // returns, and no Drop values live across `fz_open_document_with_stream`.
    unsafe {
        let stm = fz_new_stream(ctx, state, Some(next_shared), Some(drop_shared));
        (*stm).seek = Some(seek_shared);
        (*stm).rp = ptr.cast_mut();
        (*stm).wp = ptr.add(len).cast_mut();
        (*stm).pos = i64::try_from(len).unwrap_or(i64::MAX);
        PENDING_STREAM.with(|s| s.set(stm));
        fz_open_document_with_stream(ctx, magic, stm)
    }
}

unsafe extern "C" fn next_shared(
    _ctx: *mut fz_context,
    _stm: *mut fz_stream,
    _max: usize,
) -> c_int {
    -1
}

unsafe extern "C" fn seek_shared(
    _ctx: *mut fz_context,
    stm: *mut fz_stream,
    mut offset: i64,
    whence: c_int,
) {
    // SAFETY: `stm` is a live memory stream created by `open_shared`, with
    // `rp` within `[wp - pos, wp]`.
    unsafe {
        let remaining = (*stm).wp.offset_from((*stm).rp) as i64;
        let pos = (*stm).pos - remaining;
        if whence == 1 {
            offset = pos.saturating_add(offset);
        } else if whence == 2 {
            offset = (*stm).pos.saturating_add(offset);
        }
        let target = offset.clamp(0, (*stm).pos);
        let back = usize::try_from((*stm).pos - target).unwrap_or(0);
        (*stm).rp = (*stm).wp.sub(back);
    }
}

unsafe extern "C" fn drop_shared(_ctx: *mut fz_context, state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: `state` came from `Box::into_raw(Box::new(Arc<Vec<u8>>))`.
        unsafe { drop(Box::from_raw(state.cast::<Arc<Vec<u8>>>())) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_the_exact_shape() {
        assert_eq!(
            parse_inner("Context { inner: 0x1f00 }", "Context"),
            Some(0x1f00)
        );
        assert_eq!(parse_inner("Context { inner: 0x0 }", "Context"), None);
        assert_eq!(
            parse_inner("Context { inner: 0x1f00, x: 1 }", "Context"),
            None
        );
        assert_eq!(parse_inner("Document { inner: 0x1f00 }", "Context"), None);
        assert_eq!(parse_inner("Context { inner: 1f00 }", "Context"), None);
    }

    /// Fails if a `mupdf` upgrade changes the `Debug` shape we rely on.
    #[test]
    fn debug_format_is_understood() {
        assert!(context_ptr().is_some(), "{:?}", Context::get());
        let cookie = mupdf::Cookie::new().expect("a cookie");
        assert!(cookie_addr(&cookie).is_some(), "{cookie:?}");
        let obj = mupdf::pdf::PdfObject::new_int(1).expect("an object");
        assert!(
            parse_inner(&format!("{obj:?}"), "PdfObject").is_some(),
            "{obj:?}"
        );
    }

    #[test]
    fn shared_bytes_releases_arc_on_drop_and_error() {
        let bad = Arc::new(b"not a pdf".to_vec());
        assert!(open_shared_bytes(bad.clone(), "file.pdf").is_err());
        assert_eq!(Arc::strong_count(&bad), 1);

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/pdf/01-text-outline.pdf");
        let good = Arc::new(std::fs::read(&path).expect("fixture"));
        let doc = open_shared_bytes(good.clone(), "file.pdf").expect("opens");
        assert!(doc.is_pdf());
        assert!(Arc::strong_count(&good) >= 2);
        drop(doc);
        assert_eq!(Arc::strong_count(&good), 1);
    }
}
