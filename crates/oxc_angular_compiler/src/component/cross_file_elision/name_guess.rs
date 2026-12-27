//! How much the name of a module suggests that it has an export: `./button.options` for
//! `TUI_BUTTON_OPTIONS`.

pub(super) struct NameGuess {
    /// The name of the export in lower case, without `_` and `$`.
    letters: Vec<u8>,
    /// Which letters follow each other in it: a bit for each, by [`pair`].
    pairs: [u32; 32],
}

/// The place that [`NameGuess::pairs`] has for these two letters, in any case.
fn pair(first: u8, second: u8) -> (usize, u32) {
    (usize::from(first & 31), 1 << (second & 31))
}

impl NameGuess {
    pub(super) fn new(name: &str) -> Self {
        let letters = name.bytes().filter(|byte| !matches!(byte, b'_' | b'$'));
        let letters: Vec<u8> = letters.map(|byte| byte.to_ascii_lowercase()).collect();
        let mut pairs = [0; 32];
        for letters in letters.windows(2) {
            let (first, second) = pair(letters[0], letters[1]);
            pairs[first] |= second;
        }
        Self { letters, pairs }
    }

    /// How many letters of the last part of the path `module` are in words that the export has in
    /// its name.
    pub(super) fn likeness(&self, module: &str) -> usize {
        let file = module.as_bytes().rsplit(|byte| *byte == b'/').next().unwrap_or_default();
        let words = file.split(|byte| !byte.is_ascii_alphanumeric());
        words.filter(|word| self.has(word)).map(<[u8]>::len).sum()
    }

    fn has(&self, word: &[u8]) -> bool {
        // A single letter is in most names.
        let [first, second, ..] = word else { return false };
        let (first, second) = pair(*first, *second);
        self.pairs[first] & second != 0
            && self.letters.windows(word.len()).any(|letters| letters.eq_ignore_ascii_case(word))
    }
}

#[cfg(test)]
mod tests {
    use super::NameGuess;

    #[test]
    fn a_module_that_has_words_of_the_name_is_likely() {
        let likeness = |name, module| NameGuess::new(name).likeness(module);
        assert_eq!(likeness("TUI_BUTTON_OPTIONS", "./button.options"), 13);
        assert_eq!(likeness("tuiButtonOptionsProvider", "./Button.directive"), 6);
        assert_eq!(likeness("AuthService", "@app/button/services"), 0);
        assert_eq!(likeness("AuthService", "../auth/a.auth-service.ts"), 11);
        assert_eq!(likeness("Http2Client", "./http2"), 5);
        assert_eq!(likeness("A", "./a"), 0);
        assert_eq!(likeness("Straße", "./straße"), 4);
        assert_eq!(likeness("", ""), 0);
    }
}
