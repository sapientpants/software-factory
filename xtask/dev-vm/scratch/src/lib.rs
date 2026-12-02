//! The crate of the scratch repository. The factory's runs on this repository
//! change it; nothing depends on it.

/// The words of `text`, split at white space, in reverse order and joined by
/// one space.
///
/// ```
/// assert_eq!(sf_scratch::reversed_words("one two  three"), "three two one");
/// ```
#[must_use]
pub fn reversed_words(text: &str) -> String {
    text.split_whitespace().rev().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::reversed_words;

    #[test]
    fn the_words_come_in_reverse_order() {
        assert_eq!(reversed_words("a b c"), "c b a");
    }

    #[test]
    fn a_text_of_white_space_has_no_words() {
        assert_eq!(reversed_words(" \t\n"), "");
    }
}
