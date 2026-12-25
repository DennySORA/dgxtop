//! The tables of `/proc`, read in place: a row by how it begins, its columns
//! by their order.

use std::num::ParseIntError;

use dgxtop_core::reading::Missing;

/// The rows of a table.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rows<'text> {
    text: &'text str,
    /// The rows below the one found last.
    below: &'text str,
}

impl<'text> Rows<'text> {
    pub(crate) const fn new(text: &'text str) -> Self {
        Self { text, below: text }
    }

    /// What follows `head` on the row that begins with it. The kernel writes
    /// the rows in one order, so asked for in that order each is found at
    /// once.
    pub(crate) fn after(&mut self, head: &str) -> Option<&'text str> {
        let (row, below) = find(self.below, head).or_else(|| find(self.text, head))?;
        self.below = below;
        Some(row)
    }
}

/// The rest of the row that begins with `head`, and the rows below it.
fn find<'text>(mut text: &'text str, head: &str) -> Option<(&'text str, &'text str)> {
    while !text.is_empty() {
        let (row, below) = text.split_once('\n').unwrap_or((text, ""));
        if let Some(rest) = row.strip_prefix(head) {
            return Some((rest, below));
        }
        text = below;
    }
    None
}

/// The first `N` columns of `row`, all of them numbers.
pub(crate) fn numbers<const N: usize>(row: &str) -> Result<[u64; N], Missing> {
    let mut columns = row.split_ascii_whitespace();
    let mut numbers = [0; N];
    for number in &mut numbers {
        // An older kernel writes fewer.
        let column = columns.next().ok_or(Missing::Unsupported)?;
        let parsed = column.parse();
        *number = parsed.map_err(|_error: ParseIntError| Missing::Invalid)?;
    }
    Ok(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "cpu  1 2 3\ncpu0 4 5 x\ncpu10 6\nintr 9";

    #[test]
    fn a_row_is_found_by_its_whole_head() {
        let mut rows = Rows::new(TABLE);
        assert_eq!(rows.after("cpu1 "), None, "cpu10 is another");
        assert_eq!(rows.after("cpu0 "), Some("4 5 x"));
        assert_eq!(rows.after("cpu10 "), Some("6"));
        assert_eq!(rows.after("cpu "), Some(" 1 2 3"), "above the last one");
        assert_eq!(rows.after("intr "), Some("9"));
        assert_eq!(Rows::new("").after(""), None);
    }

    #[test]
    fn columns_are_numbers_or_the_row_says_why_not() {
        assert_eq!(numbers::<2>("  4 5 x"), Ok([4, 5]));
        assert_eq!(numbers::<3>("4 5 x"), Err(Missing::Invalid));
        assert_eq!(numbers::<3>("4 5"), Err(Missing::Unsupported));
        assert_eq!(numbers::<1>("-1"), Err(Missing::Invalid));
    }
}
