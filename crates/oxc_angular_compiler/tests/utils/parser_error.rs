//! The text of an expression error as ngtsc's parser writes it.

/// `message` without the two things that say where an expression error is: `Parser Error: ` in
/// front of it and ` in file@line:column` behind. `parser_error_text_test` checks the whole text.
/// The errors of a `host` are one message with a line for each, and an expression may have several
/// lines.
pub fn without_parser_position(message: &str) -> String {
    let strip = |line: &str| {
        let text = line.strip_prefix("Parser Error: ").unwrap_or(line);
        let is_position = |tail: &str| {
            tail.rsplit_once('@').and_then(|(_, at)| at.split_once(':')).is_some_and(
                |(line, column)| line.parse::<u32>().is_ok() && column.parse::<u32>().is_ok(),
            )
        };
        match text.rsplit_once(" in ") {
            Some((text, tail)) if is_position(tail) => text.to_string(),
            _ => text.to_string(),
        }
    };
    message.split('\n').map(strip).collect::<Vec<_>>().join("\n")
}
