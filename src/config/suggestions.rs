/// The closest declared key within a small edit distance, compared both as a
/// full path and by its last segment so `capacity.max_sesions` and
/// `max_sessions` both find `capacity.max_sessions`.
#[must_use]
pub fn closest<'a>(input: &str, known: &[&'a str]) -> Option<&'a str> {
    let leaf = input.rsplit('.').next().unwrap_or(input);
    known
        .iter()
        .map(|candidate| {
            let candidate_leaf = candidate.rsplit('.').next().unwrap_or(candidate);
            let distance = edit_distance(input, candidate).min(edit_distance(leaf, candidate_leaf));
            (distance, *candidate)
        })
        .filter(|(distance, candidate)| *distance <= 2.max(candidate.len() / 5))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    for (row, left_char) in left.chars().enumerate() {
        let mut current = vec![row + 1; right.len() + 1];
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != *right_char);
            current[column + 1] = substitution
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        previous = current;
    }
    previous[right.len()]
}
