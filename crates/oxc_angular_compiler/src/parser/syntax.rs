//! The template syntax of each Angular version.

use crate::component::{AngularVersion, Prerelease};

/// The template syntax a version of Angular's compiler reads, computed once for a template
/// ([`Self::of`]).
///
/// Newer syntax is an error in an older compiler, or means something else: `in` was a property
/// name before v20.0, `x += 1` two operators before v20.1, and `@boundary {` text before v22.2.
/// The default is the syntax of the latest version.
///
/// Each cutoff below is the first of the published `@angular/compiler` versions with the syntax.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateSyntax {
    /// Template literals: `` `a${b}` `` (v19.2.0-next.0+).
    pub template_literals: bool,
    /// A `}` closes the `{` or `${` opened last (v19.2.14+ / v20.0.0-rc.3+). Before, it closed
    /// a `${` only when no `{` at all was open, so `` {a: `${b}`} `` was an error.
    pub nested_template_literals: bool,
    /// The parser goes on at the `}` of a `${` after an error in it (v20.3.3+ / v21.0.0-next.6+).
    /// Before, that `}` was no brace but an operator, which no error stopped at.
    pub recovers_at_template_braces: bool,
    /// `**`, and `void` as an operator, not a name (v20.0.0-next.0+).
    pub exponentiation_and_void: bool,
    /// Tagged template literals: `` tag`a` `` (v20.0.0-next.1+).
    pub tagged_templates: bool,
    /// `in` as an operator, not a name (v20.0.0-next.8+).
    pub in_operator: bool,
    /// `in` where an expression is expected reads as the string `'in'` (v20.0.0-next.8 to
    /// v21.2).
    pub in_reads_as_string: bool,
    /// `+=`, `-=`, `*=`, `/=`, `%=`, `**=`, `&&=`, `||=` and `??=` (v20.1.0-next.3+).
    pub compound_assignment: bool,
    /// Regular expression literals (v21.0.0-next.5+).
    pub regular_expressions: bool,
    /// Spread elements: `[...a]`, `{...a}` and `f(...a)` (v21.1.0-rc.0+).
    pub spread: bool,
    /// Arrow functions, and `instanceof` as an operator, not a name (v21.2.0-next.0+).
    pub arrow_functions_and_instanceof: bool,
    /// The parameters of an arrow function in an interpolation are where they are in the template
    /// (v22.2.6+ / v22.3.0-rc.0+). Before, they were where they are in the expression.
    pub located_arrow_function_parameters: bool,
    /// `++` and `--` (v22.3.0-next.0+).
    pub increment_and_decrement: bool,
    /// A `${` of a template literal must close after its expression (v22.2.4+ /
    /// v22.3.0-next.3+). Before, `` `${a b}` `` read as `` `${a}` ``.
    pub checks_template_literal_expressions: bool,
    /// A backslash before a quote or slash is no part of a `//` comment or of the string before
    /// it (v22.2.4+ / v22.3.0-next.3+). Before, `'\'' // c` had no comment, and `/[/]\//` had one.
    pub escapes_before_comments: bool,
    /// A lexer error skipped after another error is located at the token whose index is the
    /// error's column, so mostly "at the end of the expression" (v20.1.0-next.3+). Before, it was
    /// located at the error itself.
    pub misplaces_skipped_lexer_errors: bool,
    /// `()` is not the empty expression (v20.0.0-next.2+,
    /// [`AngularVersion::keeps_parenthesized_expressions`]). Before, `a[()]` was an empty key too.
    pub empty_parentheses: bool,
    /// `(a` is "Missing closing parentheses" (v20.0.1+ / v20.1.0-next.0+), not
    /// "Missing expected )".
    pub reports_missing_parentheses: bool,

    /// An error in one `{{ }}` of a text is reported at it and prints its expression (v20.1.0-rc.0+).
    /// Before, it was reported at the whole text, and printed all of it.
    ///
    /// The parser before v20.1.0-next.0 also has one list of errors for all expressions, so
    /// `[a]="[,]" [b]="c"` reports the error of `a` a second time at `b`, and at every expression
    /// after it. That is not copied: each error is reported once, at its own expression.
    pub interpolation_error_spans: bool,

    /// An `@` that starts no known block or `@let` is text (v20.1.1+ / v20.2.0-next.1+). Before,
    /// every `@` started a block, so `me@example.com` was an incomplete block.
    pub text_at_signs: bool,
    /// `@content` blocks (v22.1.0-next.0+).
    pub content_blocks: bool,
    /// `@boundary` blocks (v22.2.0-next.6+).
    pub boundary_blocks: bool,
    /// A `@case` or `@default` without a body, before another one (v21.1.0-rc.0+).
    pub consecutive_cases: bool,
    /// `@default never;` (v21.2.0-rc.0+).
    pub default_never: bool,
    /// `@default never(a);` (v22.0.0-next.5+).
    pub default_never_expression: bool,
    /// Whitespace between the words of `@else if` and `@default never` is read as one space
    /// (v22.1.0-next.4+). Before, `@default  never;` was an incomplete block.
    pub normalized_block_names: bool,
    /// `// a` and `/* a */` comments in a start tag (v22.0.0-next.5+).
    pub tag_comments: bool,
    /// `<?a ?>` (v22.0.7+ / v22.1.0-next.6+). Before, it was text.
    pub processing_instructions: bool,
    /// A `[` in an attribute name that starts with one (`[class.a[b c]]`) reads up to its `]`
    /// (v20.2.0-next.2+). Before, the name ended at the first space.
    pub bracketed_attribute_names: bool,
    /// The name of an entity can have digits: `&sup2;` (v21.2.5+ / v22.0.0-next.4+). Before, the
    /// name ended at the first digit, so `&sup2;` and `&x1;` were text.
    pub digits_in_entity_names: bool,
    /// `&#;` and `&#x110000;` are errors (v20.3.7+ / v21.0.0-next.9+). Before, they were the
    /// character of the low 16 bits of the number. So was every other number, which is not copied:
    /// `&#128512;` is one character in all versions.
    pub checks_code_points: bool,
    /// The error of a `}` that closes no block names the element left open (v21.2.0-rc.0+).
    pub names_element_in_closing_block_error: bool,

    /// What follows `as` in `@if (a; as b)` must be an identifier (v19.2.5+ / v20.0.0-next.5+).
    pub checks_alias_names: bool,
    /// `@else if (a; as b)` (v20.2.0-rc.0+).
    pub else_if_alias: bool,
    /// The name in `let a = $index` of `@for` must be an identifier, and a `let` with another error
    /// declares its variable too (v22.2.0-next.6+).
    pub checks_let_names: bool,
    /// The options object of a `viewport` trigger (v21.0.0-next.8+). Before, a trigger's
    /// parameter was always the name of an element.
    pub viewport_options: bool,
    /// The parser itself no longer checks that the `@placeholder` of a trigger without
    /// parameters has one root element (v20.0.1+ / v20.1.0-next.0+).
    pub triggers_without_placeholder: bool,

    /// The name of a tag or attribute loses a leading colon (`:foo`), as before v22.3.0-rc.0
    /// (see [`AngularVersion::drops_leading_colon_of_names`]).
    pub drops_leading_colon: bool,
}

impl TemplateSyntax {
    /// The syntax of the latest version.
    pub const LATEST: Self = Self {
        template_literals: true,
        nested_template_literals: true,
        recovers_at_template_braces: true,
        exponentiation_and_void: true,
        tagged_templates: true,
        in_operator: true,
        in_reads_as_string: false,
        compound_assignment: true,
        regular_expressions: true,
        spread: true,
        arrow_functions_and_instanceof: true,
        located_arrow_function_parameters: true,
        increment_and_decrement: true,
        checks_template_literal_expressions: true,
        escapes_before_comments: true,
        misplaces_skipped_lexer_errors: true,
        empty_parentheses: true,
        reports_missing_parentheses: true,
        interpolation_error_spans: true,
        text_at_signs: true,
        content_blocks: true,
        boundary_blocks: true,
        consecutive_cases: true,
        default_never: true,
        default_never_expression: true,
        normalized_block_names: true,
        tag_comments: true,
        processing_instructions: true,
        bracketed_attribute_names: true,
        digits_in_entity_names: true,
        checks_code_points: true,
        names_element_in_closing_block_error: true,
        checks_alias_names: true,
        else_if_alias: true,
        checks_let_names: true,
        viewport_options: true,
        triggers_without_placeholder: true,
        drops_leading_colon: false,
    };

    /// The syntax `version` reads; the latest without a version.
    pub fn of(version: Option<AngularVersion>) -> Self {
        let Some(version) = version else {
            return Self::LATEST;
        };
        let next = |major, minor, n| {
            AngularVersion::new(major, minor, 0).with_prerelease(Prerelease::Next(n))
        };
        let rc = |major, minor, n| {
            AngularVersion::new(major, minor, 0).with_prerelease(Prerelease::Rc(n))
        };
        let since = |cutoffs: &[AngularVersion]| version.fixed_since(cutoffs);
        let in_operator = since(&[next(20, 0, 8)]);
        Self {
            template_literals: since(&[next(19, 2, 0)]),
            nested_template_literals: since(&[AngularVersion::new(19, 2, 14), rc(20, 0, 3)]),
            recovers_at_template_braces: since(&[AngularVersion::new(20, 3, 3), next(21, 0, 6)]),
            exponentiation_and_void: since(&[next(20, 0, 0)]),
            tagged_templates: since(&[next(20, 0, 1)]),
            in_operator,
            in_reads_as_string: in_operator && !since(&[next(22, 0, 0)]),
            compound_assignment: since(&[next(20, 1, 3)]),
            regular_expressions: since(&[next(21, 0, 5)]),
            spread: since(&[rc(21, 1, 0)]),
            arrow_functions_and_instanceof: since(&[next(21, 2, 0)]),
            located_arrow_function_parameters: since(&[
                AngularVersion::new(22, 2, 6),
                rc(22, 3, 0),
            ]),
            increment_and_decrement: since(&[next(22, 3, 0)]),
            checks_template_literal_expressions: since(&[
                AngularVersion::new(22, 2, 4),
                next(22, 3, 3),
            ]),
            escapes_before_comments: since(&[AngularVersion::new(22, 2, 4), next(22, 3, 3)]),
            misplaces_skipped_lexer_errors: since(&[next(20, 1, 3)]),
            empty_parentheses: since(&[next(20, 0, 2)]),
            reports_missing_parentheses: since(&[AngularVersion::new(20, 0, 1), next(20, 1, 0)]),
            interpolation_error_spans: since(&[rc(20, 1, 0)]),
            text_at_signs: since(&[AngularVersion::new(20, 1, 1), next(20, 2, 1)]),
            content_blocks: since(&[next(22, 1, 0)]),
            boundary_blocks: since(&[next(22, 2, 6)]),
            consecutive_cases: since(&[rc(21, 1, 0)]),
            default_never: since(&[rc(21, 2, 0)]),
            default_never_expression: since(&[next(22, 0, 5)]),
            normalized_block_names: since(&[next(22, 1, 4)]),
            tag_comments: since(&[next(22, 0, 5)]),
            processing_instructions: since(&[AngularVersion::new(22, 0, 7), next(22, 1, 6)]),
            bracketed_attribute_names: since(&[next(20, 2, 2)]),
            digits_in_entity_names: since(&[AngularVersion::new(21, 2, 5), next(22, 0, 4)]),
            checks_code_points: since(&[AngularVersion::new(20, 3, 7), next(21, 0, 9)]),
            names_element_in_closing_block_error: since(&[rc(21, 2, 0)]),
            checks_alias_names: since(&[AngularVersion::new(19, 2, 5), next(20, 0, 5)]),
            else_if_alias: since(&[rc(20, 2, 0)]),
            checks_let_names: since(&[next(22, 2, 6)]),
            viewport_options: since(&[next(21, 0, 8)]),
            triggers_without_placeholder: since(&[AngularVersion::new(20, 0, 1), next(20, 1, 0)]),
            drops_leading_colon: version.drops_leading_colon_of_names(),
        }
    }
}

/// What starts and ends an interpolation: `{{` and `}}`, or a component's `interpolation`, which
/// Angular read before 21.0.0-next.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterpolationMarkers<'a> {
    /// The start marker.
    pub start: &'a str,
    /// The end marker.
    pub end: &'a str,
}

impl InterpolationMarkers<'_> {
    /// The markers as the options of a parse hold them.
    pub fn to_owned(self) -> (String, String) {
        (self.start.to_string(), self.end.to_string())
    }

    /// The message of Angular's `assertInterpolationSymbols` when a marker means something else in
    /// a template.
    pub fn error(&self) -> Option<String> {
        let is_unusable = |marker: &str| {
            let mut chars = marker.chars();
            marker.contains(['@', '<', '>'])
                || marker.starts_with("//")
                || matches!((chars.next(), chars.next()), (Some('{' | '}'), None))
                || marker.bytes().zip(marker.bytes().skip(1)).any(|(first, second)| {
                    first == b'&' && (second == b'#' || second.is_ascii_alphabetic())
                })
                || marker.chars().all(crate::util::chars::is_js_whitespace)
        };
        (is_unusable(self.start) || is_unusable(self.end)).then(|| {
            format!("['{}', '{}'] contains unusable interpolation symbol.", self.start, self.end)
        })
    }
}

impl Default for InterpolationMarkers<'_> {
    fn default() -> Self {
        Self { start: "{{", end: "}}" }
    }
}

impl Default for TemplateSyntax {
    fn default() -> Self {
        Self::LATEST
    }
}
