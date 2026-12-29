//! The messages of TypeScript 5 and 6, where 7 has other words for the same error.

use crate::diagnostic::Diagnostic;
use crate::library::TypeScriptVersion;

/// The code of a message, the first version with the words of TypeScript 7 since 5.5, some of
/// these, and what earlier versions have in their place.
type Change = (i32, TypeScriptVersion, &'static str, &'static str);

const ONLY_7: TypeScriptVersion = (7, 0);

const CHANGES: [Change; 11] = [
    (
        1286,
        (5, 9),
        "ECMAScript imports and exports cannot be written in a CommonJS file under 'verbatimModuleSyntax'.",
        "ESM syntax is not allowed in a CommonJS module when 'verbatimModuleSyntax' is enabled.",
    ),
    (1293, (5, 9), "ECMAScript module syntax", "ESM syntax"),
    (1324, (5, 6), "'node16', 'nodenext', or 'preserve'", "'node16', or 'nodenext'"),
    (1344, ONLY_7, "A label", "'A label"),
    (1355, (6, 0), "assertion can", "assertions can"),
    (2725, (5, 9), "ES5 and above", "ES5"),
    (2815, (5, 9), " or class static initialization blocks", ""),
    (5024, ONLY_7, "type enum", "type string"),
    (5090, ONLY_7, "are not allowed.", "are not allowed when 'baseUrl' is not set."),
    (
        5096,
        (6, 0),
        "one of 'noEmit', 'emitDeclarationOnly', or 'rewriteRelativeImportExtensions'",
        "either 'noEmit' or 'emitDeclarationOnly'",
    ),
    (
        8030,
        ONLY_7,
        "A JSDoc '@type' tag on a function must have a signature with the correct number of arguments.",
        "The type of a function declaration must match the function's signature.",
    ),
];

/// The errors that name the kinds of modules that allow something.
const ERRORS_WITH_MODULE_KINDS: [i32; 8] = [1323, 1324, 1343, 1378, 1432, 2821, 2823, 2854];
/// Those kinds, with the first version that has them.
const MODULE_KINDS: [(TypeScriptVersion, &str); 2] =
    [((5, 8), "'node18', "), ((5, 9), "'node20', ")];

/// Gives an error of TypeScript 7 the message of another version.
pub fn use_message_of(version: TypeScriptVersion, error: &mut Diagnostic) {
    if version >= ONLY_7 {
        return;
    }
    // There is also one that says what to do.
    if error.code == 1295 && version < (5, 9) {
        error.code = 1286;
        error.message = CHANGES[0].3.into();
        return;
    }
    let text = &mut error.message.text;
    if error.code == 2882 && version < (6, 0) {
        error.code = 2307;
        let words = "Cannot find module or type declarations for side-effect import of ";
        if let Some(name) = text.strip_prefix(words).and_then(|name| name.strip_suffix('.')) {
            *text = format!("Cannot find module {name} or its corresponding type declarations.");
        }
        return;
    }
    if ERRORS_WITH_MODULE_KINDS.contains(&error.code) {
        for (since, kind) in MODULE_KINDS {
            if version < since {
                *text = text.replacen(kind, "", 1);
            }
        }
    }
    for (code, since, words, before) in CHANGES {
        if code == error.code && version < since {
            *text = text.replacen(words, before, 1);
        }
    }
}
