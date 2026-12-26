/* SPDX-License-Identifier: AGPL-3.0-or-later */
// The EPUB module owns the chapter list. Both operations below walk it once,
// never seek to one absolute page through all the earlier chapters (GitHub #53).
int
kitab_epub_set_spine_sizes(fz_context *ctx, fz_document *base, const float (*sizes)[2], size_t len)
{
	epub_document *doc;
	epub_chapter *ch;
	size_t i = 0;
	if (base->layout != epub_layout)
		return 0;
	doc = (epub_document *)base;
	for (ch = doc->spine; ch; ch = ch->next)
		i++;
	/* MuPDF can skip a bad or unknown spine item. Never shift the rest. */
	if (i != len || !len)
		return 0;
	for (i = 0, ch = doc->spine; ch; ch = ch->next, i++) {
		ch->kitab_w = sizes[i][0];
		/* Kitab tries more height when a chapter spills onto another page.
		 * Don't stretch the other spine items once they already fit. */
		if (ch->kitab_pages != 1)
			ch->kitab_h = sizes[i][1];
		ch->kitab_pages = 0;
	}
	if (doc->accel)
		invalidate_accelerator(ctx, doc->accel);
	return 1;
}

/* Only called after page_count at the current layout. Copy the actual bounds
 * (including MuPDF's margins and minimum size), not the author's raw viewport.
 * No MuPDF calls, allocations, or exceptions. */
int
kitab_epub_get_page_sizes(fz_document *base, float (*out)[2], size_t len)
{
	epub_document *doc;
	epub_chapter *ch;
	size_t written = 0;
	if (base->layout != epub_layout)
		return 0;
	doc = (epub_document *)base;
	for (ch = doc->spine; ch; ch = ch->next) {
		if (ch->kitab_pages < 1 || (size_t)ch->kitab_pages > len - written)
			return 0;
		for (int i = 0; i < ch->kitab_pages; i++, written++) {
			out[written][0] = ch->kitab_bound_w;
			out[written][1] = ch->kitab_bound_h;
		}
	}
	return written == len;
}
