//! What to show of a long route: the parts it is about, and the names around them.
//!
//! An international route fills a card or a row of a table, and what is wrong with
//! it is often its first or its last name. So a route of more than [`SHORT`] names
//! is shown as each of those parts with [`AROUND`] names around it, and whoever
//! writes it puts [`LEFT_OUT`] where names are missing. `DCT` is no name.

use itertools::Itertools;
use std::ops::Range;

/// Stands for the names that are left out.
pub const LEFT_OUT: &str = "…";

/// A route of so many names is still shown whole.
const SHORT: usize = 10;
/// How many names are shown around a part.
const AROUND: usize = 5;
/// How many of them come before it. What the route lacks on one side is shown on
/// the other.
const BEFORE: usize = 2;

/// Which words of a route to show, in order: all of them for a short one, or for
/// one that is about no part.
///
/// `is_name` says of each word whether it is a name. `parts` are the words it is
/// about; an empty range is a place between two words, where something is gone.
pub fn excerpt(
    is_name: &[bool],
    parts: impl IntoIterator<Item = Range<usize>>,
) -> Vec<Range<usize>> {
    // from here to the end the ranges are of names; `names` has the word of each
    let names: Vec<usize> = is_name.iter().positions(|is_name| *is_name).collect();
    let names_before = |word: usize| names.partition_point(|name| *name < word);
    let parts = parts.into_iter();
    let parts = merged(parts.map(|part| names_before(part.start)..names_before(part.end)));
    if names.len() <= SHORT || parts.is_empty() {
        return vec![0..is_name.len()];
    }
    let with_surroundings = parts.into_iter().map(|part| {
        let left = names.len() - part.end;
        let before = part.start.min(BEFORE.max(AROUND.saturating_sub(left)));
        let after = left.min(AROUND - before);
        part.start - before..part.end + after
    });
    let words = merged(with_surroundings).into_iter().map(|shown| {
        // a `DCT` at the route's end is shown with it, one beside a gap isn't
        let start = match shown.start {
            0 => 0,
            first => names[first],
        };
        let end = match shown.end {
            end if end == names.len() => is_name.len(),
            end => names[end - 1] + 1,
        };
        start..end
    });
    words.collect()
}

/// The ranges in order, those that touch as one.
fn merged(ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    ranges
        .sorted_by_key(|range| range.start)
        .coalesce(|range, next| match next.start <= range.end {
            true => Ok(range.start..range.end.max(next.end)),
            false => Err((range, next)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words shown of a route in which the parts are between stars; a star on
    /// its own is a place where something is gone.
    fn shown(route: &str) -> String {
        let (mut words, mut parts) = (Vec::new(), Vec::new());
        for word in route.split(' ') {
            if word == "*" {
                parts.push(words.len()..words.len());
                continue;
            }
            if word.starts_with('*') {
                parts.push(words.len()..words.len() + 1);
            }
            words.push(word);
        }
        let is_name: Vec<bool> = words.iter().map(|word| *word != "DCT").collect();
        let ranges = excerpt(&is_name, parts);
        let mut text: Vec<&str> = Vec::new();
        let mut at = 0;
        for range in ranges {
            text.extend((range.start > at).then_some(LEFT_OUT));
            text.extend(&words[range.clone()]);
            at = range.end;
        }
        text.extend((at < words.len()).then_some(LEFT_OUT));
        text.join(" ")
    }

    #[test]
    fn a_long_route_is_shown_as_its_part_and_five_names_around_it() {
        for (route, expected) in [
            // at the start, at the end, in the middle
            ("*S* A B C D E F G H I J K", "*S* A B C D E …"),
            ("A B C D E F G H I J K *S*", "… G H I J K *S*"),
            ("A B C D E F *S* G H I J K", "… E F *S* G H I …"),
            // what one side lacks is on the other
            ("A *S* B C D E F G H I J K", "A *S* B C D E …"),
            ("A B C D E F G H I J *S* K", "… G H I J *S* K"),
            ("A B C D E F G H I *S* J K", "… G H I *S* J K"),
            // a part of several names
            ("*S* *T* A B C D E F G H I", "*S* *T* A B C D E …"),
            // `DCT` is no name, and isn't left beside a gap
            (
                "*S* DCT A DCT B DCT C DCT D DCT E DCT F G H I J",
                "*S* DCT A DCT B DCT C DCT D DCT E …",
            ),
            (
                "A B C D E DCT F DCT G DCT H DCT I DCT J DCT *S* DCT",
                "… F DCT G DCT H DCT I DCT J DCT *S* DCT",
            ),
            // names that are gone, with nothing in their place
            ("A B C D E F * G H I J K", "… E F G H I …"),
            ("A B C D E F G H I J K *", "… G H I J K"),
        ] {
            assert_eq!(shown(route), expected, "{route}");
        }
    }

    #[test]
    fn each_of_two_parts_has_its_surroundings() {
        for (route, expected) in [
            (
                "*S* A B C D E F G H I J K L M *T*",
                "*S* A B C D E … I J K L M *T*",
            ),
            // near each other they are one piece
            ("*S* A B C *T* D E F G H I J K", "*S* A B C *T* D E F …"),
            // and nothing is left out where their surroundings meet
            ("*S* A B C D E F G H I J *T*", "*S* A B C D E F G H I J *T*"),
        ] {
            assert_eq!(shown(route), expected, "{route}");
        }
    }

    #[test]
    fn a_short_route_and_one_about_no_part_are_shown_whole() {
        for route in [
            "*S* A B C D E F G H I",
            "*S* DCT A DCT B DCT C DCT D DCT E DCT F DCT G DCT H DCT I",
            "A B C D E F G H I J K L M N",
            "DCT",
        ] {
            assert_eq!(shown(route), route);
        }
        assert_eq!(excerpt(&[], []), [0..0]);
    }
}
