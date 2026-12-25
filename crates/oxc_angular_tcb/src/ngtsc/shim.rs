//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/shim.ts`.

/// The path of the check file of a source file: `foo.ngtypecheck.ts` for `foo.ts` and `foo.tsx`.
///
/// Upstream does not know the other extensions, so the check file of `foo.mts` is `foo.mts` itself:
/// the program that checks the templates has it in place of the source. Here it is
/// `foo.ngtypecheck.mts`, so that the source is there for the errors in it, and
/// [`replaces_source`] tells whether the check files have to do without what the source exports.
pub fn shim_for(file_name: &str) -> String {
    let split = |extension: &str| file_name.strip_suffix(extension).map(|stem| (stem, "ts"));
    let split = split(".ts").or_else(|| split(".tsx"));
    let split = split.or_else(|| Some((file_name.strip_suffix(".mts")?, "mts")));
    let split = split.or_else(|| Some((file_name.strip_suffix(".cts")?, "cts")));
    match split {
        Some((stem, extension)) => format!("{stem}.ngtypecheck.{extension}"),
        None => file_name.to_string(),
    }
}

/// Whether the check file of a source file is there in place of the source in ngtsc.
pub fn replaces_source(file_name: &str) -> bool {
    file_name.ends_with(".mts") || file_name.ends_with(".cts")
}

#[cfg(test)]
mod tests {
    use super::shim_for;

    #[test]
    fn is_next_to_the_source() {
        assert_eq!(shim_for("/a.ts/b.c.ts"), "/a.ts/b.c.ngtypecheck.ts");
        assert_eq!(shim_for("/b.tsx"), "/b.ngtypecheck.ts");
        assert_eq!(shim_for("/b.mts"), "/b.ngtypecheck.mts");
        assert_eq!(shim_for("/b.ts.cts"), "/b.ts.ngtypecheck.cts");
        assert_eq!(shim_for("/b.js"), "/b.js");
    }
}
