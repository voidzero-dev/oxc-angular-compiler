//! A faster [`str::replace`] for whole stylesheets.

use memchr::memmem;

/// `text.replace(from, to)`, with `memchr`'s vectorized search, which reads a
/// long stylesheet several times faster than the standard library's.
pub(super) fn replace_all(text: &str, from: &str, to: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for at in memmem::find_iter(text.as_bytes(), from.as_bytes()) {
        result.push_str(&text[copied..at]);
        result.push_str(to);
        copied = at + from.len();
    }
    result.push_str(&text[copied..]);
    result
}

#[cfg(test)]
mod tests {
    use super::replace_all;

    #[test]
    fn test_same_as_str_replace() {
        let cases = [
            ("", "a", "b"),
            ("abc", "abc", ""),
            ("aaaaa", "aa", "b"),
            ("x::shadow y::shadow", "::shadow", " "),
            ("width: 50%; %COMP%%COMP%", "%COMP%", "C"),
            ("é::content é", "::content", " "),
        ];
        for (text, from, to) in cases {
            assert_eq!(replace_all(text, from, to), text.replace(from, to), "{text:?}");
        }
    }
}
