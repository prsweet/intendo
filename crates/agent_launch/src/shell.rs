//! Writing a command line that a POSIX shell and `fish` read the same way.

/// The words as one line, each quoted as far as it needs to be.
pub(crate) fn command_line<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    words.into_iter().map(quote).collect::<Vec<_>>().join(" ")
}

// `fish` reads a backslash as an escape also between single quotes, so a quote
// and a backslash are written outside of them, where both shells agree.
fn quote(word: &str) -> String {
    let is_plain =
        |character: char| character.is_ascii_alphanumeric() || "_-./:,@+=".contains(character);
    if !word.is_empty() && !word.starts_with('=') && word.chars().all(is_plain) {
        return word.to_owned();
    }
    let mut quoted = String::new();
    let mut is_open = false;
    for character in word.chars() {
        let is_outside = matches!(character, '\'' | '\\');
        if is_open == is_outside {
            quoted.push('\'');
            is_open = !is_open;
        }
        if is_outside {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    if is_open {
        quoted.push('\'');
    }
    if quoted.is_empty() {
        quoted.push_str("''");
    }
    quoted
}
