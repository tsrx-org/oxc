//! Reading the whitespace and comments between the tokens of a component's header.

/// One comment, and whether a line ends between it and the next token or comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Comment<'a> {
    pub(crate) text: &'a str,
    pub(crate) ends_line: bool,
}

impl Comment<'_> {
    pub(crate) fn is_line(self) -> bool {
        self.text.starts_with("//")
    }
}

pub(crate) const fn is_line_end(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The length of the comment that `text` starts with.
fn comment_len(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        return Some(text.find(is_line_end).unwrap_or(text.len()));
    }
    text.strip_prefix("/*").map(|body| body.find("*/").map_or(text.len(), |end| end + 4))
}

/// The offset in `text` of the first token at or after `at`.
pub(crate) fn next_token(text: &str, mut at: usize) -> usize {
    loop {
        let rest = &text[at..];
        let trimmed =
            rest.trim_start_matches(|next: char| next.is_whitespace() || next == '\u{feff}');
        at += rest.len() - trimmed.len();
        match comment_len(trimmed) {
            Some(length) => at += length,
            None => return at,
        }
    }
}

/// The comments of a text without tokens.
pub(crate) fn comments(mut text: &str) -> Vec<Comment<'_>> {
    let mut found = Vec::new();
    while let Some(start) = text.find('/') {
        let length = comment_len(&text[start..]).unwrap_or(1);
        let (comment, rest) = text[start..].split_at(length);
        let gap = &rest[..rest.find('/').unwrap_or(rest.len())];
        found.push(Comment { text: comment, ends_line: gap.contains(is_line_end) });
        text = rest;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{comments, next_token};

    #[test]
    fn tokens_are_found_behind_comments() {
        assert_eq!(next_token("  /* a */ // b\n as", 0), 16);
        assert_eq!(next_token("a /* b */", 1), 9);
        assert_eq!(next_token("a", 0), 0);
    }

    #[test]
    fn comments_keep_whether_a_line_ends_after_them() {
        let found = comments(" /* a */ /* b */\n // c\n");
        let found = found.iter().map(|comment| (comment.text, comment.ends_line));
        assert_eq!(
            found.collect::<Vec<_>>(),
            [("/* a */", false), ("/* b */", true), ("// c", true)]
        );
    }
}
