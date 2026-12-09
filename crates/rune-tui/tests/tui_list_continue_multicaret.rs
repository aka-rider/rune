#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod tui_edit_common;

use tui_edit_common::{enter, marked, undo, with_carets};

#[test]
fn three_carets_in_one_run_renumber_the_tail_once_each() {
    let mut app = with_carets("1. a|\n2. b|\n3. c|\n4. d\n5. e");
    enter(&mut app);
    assert_eq!(
        marked(&mut app),
        "1. a\n2. |\n3. b\n4. |\n5. c\n6. |\n7. d\n8. e"
    );
}

#[test]
fn a_caret_on_every_item_of_a_long_run_leaves_it_numbered_without_gaps() {
    let items = 40;
    let before: Vec<String> = (1..=items).map(|n| format!("{n}. item|")).collect();
    let mut app = with_carets(&before.join("\n"));
    enter(&mut app);
    let after = marked(&mut app);
    let numbers: Vec<u32> = after
        .lines()
        .map(|line| line.split_once(". ").unwrap().0.parse().unwrap())
        .collect();
    assert_eq!(numbers, (1..=2 * items).collect::<Vec<u32>>());
}

#[test]
fn carets_in_separate_runs_renumber_only_their_own_run() {
    let mut app = with_carets("1. a|\n2. b\n\ntext\n\n1. c|\n2. d\n3. e");
    enter(&mut app);
    assert_eq!(
        marked(&mut app),
        "1. a\n2. |\n3. b\n\ntext\n\n1. c\n2. |\n3. d\n4. e"
    );
}

#[test]
fn a_caret_after_a_numbering_gap_renumbers_its_own_side_only() {
    let mut app = with_carets("1. a|\n2. b\n4. c|\n5. d\n6. e");
    enter(&mut app);
    assert_eq!(marked(&mut app), "1. a\n2. |\n3. b\n4. c\n5. |\n6. d\n7. e");
}

#[test]
fn a_caret_whose_own_number_is_off_the_run_renumbers_nothing() {
    let mut app = with_carets("1. a|\n2. b\n9. c|\n3. d");
    enter(&mut app);
    assert_eq!(marked(&mut app), "1. a\n2. |\n3. b\n9. c\n10. |\n3. d");
}

#[test]
fn nested_runs_and_their_parent_run_renumber_independently() {
    let mut app = with_carets("1. a|\n   1. x|\n   2. y\n2. b\n3. c");
    enter(&mut app);
    assert_eq!(
        marked(&mut app),
        "1. a\n2. |\n   1. x\n   2. |\n   3. y\n3. b\n4. c"
    );
}

#[test]
fn a_caret_that_removes_a_middle_item_cuts_the_run_above_it_but_not_below_it() {
    let mut app = with_carets("1. a|\n2. b\n3. |\n4. d\n5. e|\n6. f");
    enter(&mut app);
    assert_eq!(
        marked(&mut app),
        "1. a\n2. |\n3. b\n|\n4. d\n5. e\n6. |\n7. f"
    );
    undo(&mut app);
    assert_eq!(marked(&mut app), "1. a|\n2. b\n3. |\n4. d\n5. e|\n6. f");
}

#[test]
fn two_carets_in_one_run_each_cut_at_their_own_claimed_digits() {
    let mut app = with_carets("1. a|\n2. b\n3. c|\n4. d\n1|0. e");
    enter(&mut app);
    assert_eq!(
        marked(&mut app),
        "1. a\n2. |\n3. b\n4. c\n5. |\n6. d\n1\n|0. e"
    );
}
