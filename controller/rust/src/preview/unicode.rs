use super::unicode_data::{CASE_FOLD, DECIMAL, FORMAT, MULTI_FOLD, PRINTABLE, SPACE, WORD};

fn contains(ranges: &[(u32, u32)], ch: char) -> bool {
    let point = u32::from(ch);
    let candidate = ranges.partition_point(|range| range.0 <= point);
    candidate > 0 && point <= ranges[candidate - 1].1
}

pub(super) fn printable(ch: char) -> bool {
    contains(PRINTABLE, ch)
}

pub(super) fn whitespace(ch: char) -> bool {
    contains(SPACE, ch)
}

pub(super) fn word(ch: char) -> bool {
    contains(WORD, ch)
}

pub(super) fn case_fold(value: &str) -> String {
    let mut folded = String::with_capacity(value.len());
    for ch in value.chars() {
        let point = u32::from(ch);
        let candidate = CASE_FOLD.partition_point(|range| range.0 <= point);
        if candidate > 0 {
            let (start, end, stride, delta) = CASE_FOLD[candidate - 1];
            if point <= end && (point - start).is_multiple_of(stride) {
                folded.push(
                    char::from_u32(point.wrapping_add_signed(delta)).expect("valid Unicode table"),
                );
                continue;
            }
        }
        if let Ok(index) = MULTI_FOLD.binary_search_by_key(&point, |row| row.0) {
            folded.push_str(MULTI_FOLD[index].1);
        } else {
            folded.push(ch);
        }
    }
    folded
}

pub(super) fn clean_text(text: &str, max: usize) -> String {
    let printable_text: String = text
        .chars()
        .filter_map(|ch| {
            if printable(ch) {
                Some(ch)
            } else if contains(FORMAT, ch) {
                None
            } else {
                Some(' ')
            }
        })
        .collect();
    printable_text
        .split(whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

pub(super) fn decimal(ch: char) -> Option<u32> {
    let point = u32::from(ch);
    let candidate = DECIMAL.partition_point(|range| range.0 <= point);
    let (start, end) = *DECIMAL.get(candidate.checked_sub(1)?)?;
    (point <= end).then_some((point - start) % 10)
}
