-- SPDX-License-Identifier: AGPL-3.0-or-later
-- The view mode a document was last read in (GitHub #68): 'single', 'two'
-- or 'book'. NULL for a place saved before Kitab kept it; the document then
-- opens as Settings › Reading says.

ALTER TABLE reading_state ADD COLUMN spread TEXT;
