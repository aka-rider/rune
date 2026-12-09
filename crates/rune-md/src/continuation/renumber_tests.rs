use super::*;

fn run(item: &str, following: &[&str]) -> Option<Run> {
    Run::scan(&parse_prefix(item), 0, following.iter().copied())
}

fn shifted(item: &str, following: &[&str], inserted: u32) -> Vec<(usize, Range<usize>, String)> {
    run(item, following).map_or_default(|run| {
        run.siblings()
            .iter()
            .map(|s| (s.line, s.range.clone(), s.text_shifted_by(inserted)))
            .collect()
    })
}

fn edit(line: usize, range: Range<usize>, text: &str) -> (usize, Range<usize>, String) {
    (line, range, text.to_string())
}

#[test]
fn following_siblings_shift_by_the_inserted_count() {
    assert_eq!(
        shifted("1. a", &["2. b", "3. c"], 1),
        vec![edit(0, 0..1, "3"), edit(1, 0..1, "4")]
    );
    assert_eq!(
        shifted("1. a", &["2. b", "3. c"], 2),
        vec![edit(0, 0..1, "4"), edit(1, 0..1, "5")]
    );
}

#[test]
fn run_stops_at_the_first_gap() {
    assert_eq!(
        shifted("1. a", &["2. b", "4. c", "5. d"], 1),
        vec![edit(0, 0..1, "3")]
    );
}

#[test]
fn first_sibling_must_follow_the_item_directly() {
    assert!(shifted("1. a", &["3. b"], 1).is_empty());
    assert!(shifted("1. a", &["1. b", "1. c"], 1).is_empty());
    assert!(shifted("5. a", &["5. b"], 1).is_empty());
}

#[test]
fn nothing_follows_nothing_changes() {
    assert!(shifted("1. a", &[], 1).is_empty());
}

#[test]
fn item_without_an_ordered_marker_has_no_run() {
    assert!(run("- a", &["2. b"]).is_none());
    assert!(run("text", &["2. b"]).is_none());
    assert!(run("- [ ] a", &["2. b"]).is_none());
}

#[test]
fn run_stops_at_a_bullet_or_another_delimiter() {
    assert_eq!(
        shifted("1. a", &["2. b", "- x", "3. c"], 1),
        vec![edit(0, 0..1, "3")]
    );
    assert_eq!(
        shifted("1. a", &["2. b", "3) c"], 1),
        vec![edit(0, 0..1, "3")]
    );
    assert!(shifted("1) a", &["2. b"], 1).is_empty());
}

#[test]
fn run_stops_at_a_shallower_item() {
    assert_eq!(
        shifted("  1. a", &["  2. b", "3. c"], 1),
        vec![edit(0, 2..3, "3")]
    );
    assert!(shifted("  1. a", &["- x", "  2. b"], 1).is_empty());
}

#[test]
fn nested_items_belong_to_the_item_and_are_skipped() {
    assert_eq!(
        shifted("1. a", &["   1. n", "   2. m", "2. b", "3. c"], 1),
        vec![edit(2, 0..1, "3"), edit(3, 0..1, "4")]
    );
    assert_eq!(
        shifted("1. a", &["   - x", "2. b"], 1),
        vec![edit(1, 0..1, "3")]
    );
}

#[test]
fn indented_text_belongs_to_the_item_and_is_skipped() {
    assert_eq!(
        shifted("1. a", &["   more", "      deeper", "2. b"], 1),
        vec![edit(2, 0..1, "3")]
    );
}

#[test]
fn blank_lines_inside_a_loose_list_are_skipped() {
    assert_eq!(
        shifted("1. a", &["", "2. b", "", "3. c"], 1),
        vec![edit(1, 0..1, "3"), edit(3, 0..1, "4")]
    );
}

#[test]
fn unindented_text_ends_the_run() {
    assert!(shifted("1. a", &["text", "2. b"], 1).is_empty());
    assert!(shifted("1. a", &["", "text", "2. b"], 1).is_empty());
    assert!(shifted("1. a", &["# Heading", "2. b"], 1).is_empty());
    assert!(shifted("1. a", &["---", "2. b"], 1).is_empty());
}

#[test]
fn quote_depth_change_ends_the_run() {
    assert!(shifted("1. a", &["> 2. b"], 1).is_empty());
    assert!(shifted("> 1. a", &["2. b"], 1).is_empty());
    assert!(shifted("> 1. a", &["", "> 2. b"], 1).is_empty());
    assert_eq!(shifted("> 1. a", &["> 2. b"], 1), vec![edit(0, 2..3, "3")]);
}

#[test]
fn number_growing_a_digit_widens_the_edit_range_only_in_text() {
    assert_eq!(
        shifted("8. a", &["9. b", "10. c"], 1),
        vec![edit(0, 0..1, "10"), edit(1, 0..2, "11")]
    );
}

#[test]
fn leading_zeros_keep_their_width() {
    assert_eq!(
        shifted("007. a", &["008. b", "009. c"], 1),
        vec![edit(0, 0..3, "009"), edit(1, 0..3, "010")]
    );
}

#[test]
fn paren_delimiter_and_indentation_give_exact_ranges() {
    assert_eq!(shifted("\t1) a", &["\t2) b"], 1), vec![edit(0, 1..2, "3")]);
}

#[test]
fn zero_based_lists_renumber_too() {
    assert_eq!(
        shifted("0. a", &["1. b", "2. c"], 1),
        vec![edit(0, 0..1, "2"), edit(1, 0..1, "3")]
    );
}

#[test]
fn run_stops_before_a_number_that_would_pass_nine_digits() {
    assert_eq!(
        shifted("999999997. a", &["999999998. b", "999999999. c"], 1),
        vec![edit(0, 0..9, "999999999")]
    );
    assert!(shifted("999999998. a", &["999999999. b"], 1).is_empty());
}

#[test]
fn shifting_past_the_digit_limit_saturates_instead_of_overflowing() {
    let run = run("999999997. a", &["999999998. b"]).unwrap();
    assert_eq!(run.siblings()[0].text_shifted_by(2), "999999999");
    assert_eq!(run.siblings()[0].text_shifted_by(u32::MAX), "999999999");
}

#[test]
fn outdented_item_renumbers_the_parents_next_siblings() {
    let edits = shifted("2. a", &["   - nested sibling", "3. b", "4. c"], 1);
    assert_eq!(edits, vec![edit(1, 0..1, "4"), edit(2, 0..1, "5")]);
}

fn run_from(item: &str, first_line: usize, following: &[&str]) -> Run {
    Run::scan(&parse_prefix(item), first_line, following.iter().copied()).unwrap()
}

const LONG_RUN: [&str; 4] = ["2. b", "3. c", "4. d", "5. e"];

#[test]
fn a_run_reports_siblings_by_absolute_line() {
    let run = run_from("1. a", 5, &LONG_RUN);
    let lines: Vec<_> = run.siblings().iter().map(|s| s.line).collect();
    assert_eq!(lines, vec![5, 6, 7, 8]);
}

#[test]
fn the_item_a_run_was_scanned_for_shifts_every_sibling() {
    let run = run_from("1. a", 1, &LONG_RUN);
    assert_eq!(run.first_shifted_by(&parse_prefix("1. a"), 1), Some(0));
}

#[test]
fn a_later_item_of_the_run_shifts_only_the_siblings_below_it() {
    let run = run_from("1. a", 1, &LONG_RUN);
    assert_eq!(run.first_shifted_by(&parse_prefix("3. c"), 3), Some(2));
    assert_eq!(run.first_shifted_by(&parse_prefix("5. e"), 5), Some(4));
}

#[test]
fn an_item_whose_number_is_off_the_run_is_not_served_by_it() {
    let run = run_from("1. a", 1, &LONG_RUN);
    assert_eq!(run.first_shifted_by(&parse_prefix("9. c"), 3), None);
    assert_eq!(run.first_shifted_by(&parse_prefix("2. c"), 3), None);
}

#[test]
fn an_item_past_a_numbering_gap_starts_a_run_of_its_own() {
    let run = run_from("1. a", 1, &["2. b", "4. c", "5. d"]);
    assert_eq!(run.siblings().len(), 1);
    assert_eq!(run.first_shifted_by(&parse_prefix("4. c"), 3), None);
    assert!(run.ends_before(3));
}

#[test]
fn an_item_of_another_list_is_not_served_by_the_run() {
    let run = run_from("1. a", 1, &LONG_RUN);
    assert_eq!(run.first_shifted_by(&parse_prefix("3) c"), 3), None);
    assert_eq!(run.first_shifted_by(&parse_prefix("  3. c"), 3), None);
    assert_eq!(run.first_shifted_by(&parse_prefix("> 3. c"), 3), None);
}

#[test]
fn a_bullet_is_never_served_by_a_run() {
    let run = run_from("1. a", 1, &LONG_RUN);
    assert_eq!(run.first_shifted_by(&parse_prefix("- c"), 3), None);
}

#[test]
fn an_item_that_ends_the_run_is_served_with_nothing_left_to_shift() {
    let run = run_from("1. a", 1, &["2. b", "text"]);
    assert_eq!(run.first_shifted_by(&parse_prefix("2. b"), 2), Some(1));
    assert!(!run.ends_before(2));
}

#[test]
fn a_run_ends_before_the_lines_after_its_last_scanned_line() {
    let run = run_from("1. a", 1, &["2. b", "text", "3. c"]);
    assert!(!run.ends_before(2));
    assert!(run.ends_before(3));
}

#[test]
fn item_at_the_digit_limit_has_no_following_sibling_to_shift() {
    assert!(shifted("999999999. a", &["1000000000. b"], 1).is_empty());
}

#[test]
fn carriage_returns_are_tolerated() {
    assert_eq!(shifted("1. a\r", &["2. b\r"], 1), vec![edit(0, 0..1, "3")]);
}

#[test]
fn multibyte_content_does_not_disturb_ranges() {
    assert_eq!(shifted("1. é", &["2. 日本語"], 1), vec![edit(0, 0..1, "3")]);
}
