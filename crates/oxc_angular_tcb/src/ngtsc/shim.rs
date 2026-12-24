//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/shim.ts`.

/// What a check file has before anything is checked. ngtsc adds one for each source file to the
/// first program, so that the names of its files do not change later.
pub const EMPTY_CHECK_FILE: &str = "export const USED_FOR_NG_TYPE_CHECKING = true;";

/// The path of the check file of a source file: `foo.ngtypecheck.ts` for `foo.ts` and `foo.tsx`.
pub fn shim_for(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".ts").or_else(|| file_name.strip_suffix(".tsx"));
    match stem {
        Some(stem) => format!("{stem}.ngtypecheck.ts"),
        None => file_name.to_string(),
    }
}

/// The path of the source file of a check file. `None` if it is no check file.
///
/// The source can also be a `.tsx`, which the path does not say.
pub fn source_of(shim: &str) -> Option<String> {
    Some(format!("{}.ts", shim.strip_suffix(".ngtypecheck.ts")?))
}

#[cfg(test)]
mod tests {
    use super::{shim_for, source_of};

    #[test]
    fn is_next_to_the_source() {
        assert_eq!(shim_for("/a.ts/b.c.ts"), "/a.ts/b.c.ngtypecheck.ts");
        assert_eq!(shim_for("/b.tsx"), "/b.ngtypecheck.ts");
        assert_eq!(shim_for("/b.mts"), "/b.mts");
        assert_eq!(source_of("/b.ngtypecheck.ts").as_deref(), Some("/b.ts"));
        assert_eq!(source_of("/b.ts"), None);
    }
}
