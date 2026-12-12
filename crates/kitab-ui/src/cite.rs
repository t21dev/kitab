// SPDX-License-Identifier: AGPL-3.0-or-later

//! Text the right-click menus put on the clipboard: a link as Markdown, a
//! quote with where it came from, the table of contents as a list. Plain
//! functions, so the menus stay thin and the formats are tested here.

use kitab_core::OutlineItem;

/// `[text](url)`, ready to paste into Markdown. A link whose words are
/// missing or are the address itself becomes `<url>`.
pub fn markdown_link(text: &str, url: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let url = url.trim();
    if words.is_empty() || words == url {
        return format!("<{url}>");
    }
    let mut label = String::with_capacity(words.len());
    for c in words.chars() {
        if matches!(c, '[' | ']' | '\\') {
            label.push('\\');
        }
        label.push(c);
    }
    let target = url
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29");
    format!("[{label}]({target})")
}

/// "Title, p. 4" or "Title, pp. 4–5", from pages as shown (labels or
/// numbers); just the title with no pages (Markdown has none).
pub fn source_line(title: &str, pages: Option<(&str, &str)>) -> String {
    match pages {
        Some((a, b)) if a == b => format!("{title}, p. {a}"),
        Some((a, b)) => format!("{title}, pp. {a}–{b}"),
        None => title.to_string(),
    }
}

/// The quote, a blank line, then "— source".
pub fn with_source(text: &str, source: &str) -> String {
    format!("{}\n\n— {source}", text.trim())
}

/// The table of contents as a Markdown list, two spaces a level, each entry
/// with its page ("Chapter 3 (p. 42)") where `page` names one (Markdown's
/// entries are sections, so it names none there).
pub fn outline_markdown(items: &[OutlineItem], page: &dyn Fn(u32) -> Option<String>) -> String {
    fn walk(
        items: &[OutlineItem],
        depth: usize,
        page: &dyn Fn(u32) -> Option<String>,
        out: &mut String,
    ) {
        for it in items {
            let title = it.title.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push_str(&"  ".repeat(depth));
            out.push_str("- ");
            out.push_str(&title);
            if let Some(p) = it.page.and_then(page) {
                out.push_str(&format!(" (p. {p})"));
            }
            out.push('\n');
            walk(&it.children, depth + 1, page, out);
        }
    }
    let mut out = String::new();
    walk(items, 0, page, &mut out);
    out.trim_end().to_string()
}

/// "Chapter 3 — p. 42", or the title alone with no page.
pub fn title_with_page(title: &str, page: Option<&str>) -> String {
    match page {
        Some(p) => format!("{title} — p. {p}"),
        None => title.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, page: Option<u32>, children: Vec<OutlineItem>) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            page,
            y: None,
            uri: None,
            open: false,
            children,
        }
    }

    #[test]
    fn markdown_link_plain() {
        assert_eq!(
            markdown_link("Kitab site", "https://example.org/"),
            "[Kitab site](https://example.org/)"
        );
    }

    #[test]
    fn markdown_link_without_words_is_autolink() {
        assert_eq!(markdown_link("  ", "https://a.b"), "<https://a.b>");
        assert_eq!(markdown_link("https://a.b", "https://a.b"), "<https://a.b>");
    }

    #[test]
    fn markdown_link_escapes() {
        assert_eq!(
            markdown_link("see [1]\n here", "https://w.org/a (b)"),
            r"[see \[1\] here](https://w.org/a%20%28b%29)"
        );
    }

    #[test]
    fn source_lines() {
        assert_eq!(source_line("Dune", Some(("4", "4"))), "Dune, p. 4");
        assert_eq!(source_line("Dune", Some(("iv", "5"))), "Dune, pp. iv–5");
        assert_eq!(source_line("Notes", None), "Notes");
        assert_eq!(
            with_source(" quote \n", "Dune, p. 4"),
            "quote\n\n— Dune, p. 4"
        );
    }

    #[test]
    fn outline_as_list() {
        let toc = vec![
            item("Part  One", Some(0), vec![item("Ch 1", Some(2), vec![])]),
            item("Online", None, vec![]),
        ];
        let md = outline_markdown(&toc, &|p| Some((p + 1).to_string()));
        assert_eq!(md, "- Part One (p. 1)\n  - Ch 1 (p. 3)\n- Online");
        let sections = outline_markdown(&toc, &|_| None);
        assert_eq!(sections, "- Part One\n  - Ch 1\n- Online");
    }

    #[test]
    fn title_and_page() {
        assert_eq!(title_with_page("Ch 3", Some("42")), "Ch 3 — p. 42");
        assert_eq!(title_with_page("Ch 3", None), "Ch 3");
    }
}
