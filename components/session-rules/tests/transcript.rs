use matrix_session_rules::transcript::*;
use proptest::prelude::*;

const PROMPT: Row<'_> = Row::Prompt { steered: false };
const STEER: Row<'_> = Row::Prompt { steered: true };

const fn answer(id: &str) -> Row<'_> {
    Row::Answer { id: Some(id) }
}

fn finished<'a>(rows: &[Row<'a>]) -> Option<&'a str> {
    last_answer(rows.iter().copied(), false)
}

#[test]
fn a_renewal_ends_the_native_context_answers_can_fork_from() {
    let mut rows = vec![PROMPT, answer("old"), PROMPT];
    assert_eq!(fork_point(&rows, "old", true, false), ForkPoint::Completed);
    rows.push(Row::Renewed { before: Some(3) });
    assert_eq!(fork_point(&rows, "old", true, false), ForkPoint::Missing);
    assert_eq!(finished(&rows), None);
    rows.extend([PROMPT, answer("new")]);
    assert_eq!(finished(&rows), Some("new"));
}

#[test]
fn only_the_last_answer_of_an_ended_turn_is_a_fork_point() {
    let rows = [
        PROMPT,
        answer("a1"),
        Row::Work,
        answer("a2"),
        answer("a2"),
        PROMPT,
        answer("b1"),
        STEER,
        answer("b2"),
    ];
    let point = |id, running| fork_point(&rows, id, true, running);
    assert_eq!(point("b1", false), ForkPoint::NotTurnFinal);
    assert_eq!(point("a1", false), ForkPoint::NotTurnFinal);
    assert_eq!(point("a2", false), ForkPoint::Completed);
    assert_eq!(point("zz", false), ForkPoint::Missing);
    assert_eq!(fork_point(&rows, "zz", false, false), ForkPoint::NotLoaded);
    assert_eq!(point("b2", false), ForkPoint::Completed);
    assert_eq!(point("b2", true), ForkPoint::Running);
    assert_eq!(point("a2", true), ForkPoint::Completed);
    // A running turn's answers do not count; a steer does not end a turn.
    assert_eq!(last_answer(rows.iter().copied(), true), Some("a2"));
    assert_eq!(finished(&rows), Some("b2"));
}

#[test]
fn a_fork_keeps_exactly_the_turn_of_its_answer() {
    let rows = [
        PROMPT,
        answer("a1"),
        Row::TurnEnded,
        PROMPT,
        answer("b1"),
        STEER,
        Row::Work,
    ];
    assert_eq!(turn_cut(&rows, "a1"), Some(Cut::After(2)));
    assert_eq!(turn_cut(&rows, "b1"), None, "that turn has not ended");
    assert_eq!(turn_cut(&rows, "zz"), None);
    assert_eq!(turn_cut(&[answer("a"), PROMPT], "a"), Some(Cut::Before(1)));
}

#[test]
fn an_ending_turn_is_named_by_its_own_last_answer() {
    let ending = |rows: &[Row<'static>]| ending_answer(rows.iter().copied());
    assert_eq!(
        ending(&[PROMPT, answer("a"), Row::Work, Row::Answer { id: None }]),
        Some("a")
    );
    assert_eq!(ending(&[answer("a"), Row::TurnEnded, Row::Work]), None);
    assert_eq!(ending(&[answer("a"), PROMPT, answer("")]), None);
    assert_eq!(ending(&[answer("a"), Row::Cleared]), None);
    assert_eq!(ending(&[PROMPT, answer("a"), STEER, Row::Work]), Some("a"));
}

#[test]
fn a_renewal_waits_until_the_agent_shows_any_output() {
    let renewed = Row::Renewed { before: Some(9) };
    let pending =
        |rows: &[Row<'static>], complete| renewal_pending(rows.iter().copied(), complete, 9);
    assert!(pending(&[answer("a"), renewed, PROMPT, Row::Other], true));
    assert!(!pending(&[Row::Renewed { before: Some(8) }, PROMPT], true));
    for output in [
        Row::Work,
        answer("b"),
        Row::Answer { id: None },
        Row::Cleared,
    ] {
        assert!(!pending(&[renewed, output], true));
    }
    assert!(pending(&[PROMPT], false));
    assert!(!pending(&[PROMPT], true));
}

fn row() -> impl Strategy<Value = Row<'static>> {
    prop_oneof![
        any::<bool>().prop_map(|steered| Row::Prompt { steered }),
        (0..4usize).prop_map(|n| Row::Answer {
            id: [Some("a"), Some("b"), Some("c"), None][n]
        }),
        Just(Row::Work),
        Just(Row::Renewed { before: Some(1) }),
        Just(Row::Cleared),
        Just(Row::TurnEnded),
        Just(Row::Other),
    ]
}

proptest! {
    /// The default point of a whole fork is always one a caller may also name.
    #[test]
    fn the_last_answer_is_a_completed_fork_point(
        rows in proptest::collection::vec(row(), 0..24),
        running in any::<bool>(),
    ) {
        if let Some(id) = last_answer(rows.iter().copied(), running) {
            let point = fork_point(&rows, id, true, running);
            prop_assert_ne!(point, ForkPoint::Missing);
        }
        if let Some(id) = last_answer(rows.iter().copied(), false) {
            prop_assert_eq!(fork_point(&rows, id, true, false), ForkPoint::Completed);
        }
    }

    /// The kept turn holds its answer, and nothing kept starts a later turn.
    #[test]
    fn a_kept_turn_ends_with_its_answer(
        rows in proptest::collection::vec(row(), 0..24),
    ) {
        if let Some(cut) = turn_cut(&rows, "a") {
            let length = match cut {
                Cut::After(index) => index + 1,
                Cut::Before(index) => index,
            };
            let last = rows[..length].iter().rposition(|row| *row == answer("a"));
            prop_assert!(last.is_some());
            prop_assert!(!rows[last.unwrap()..length].contains(&PROMPT));
            prop_assert!(!rows[length..].contains(&answer("a")));
        }
    }
}
