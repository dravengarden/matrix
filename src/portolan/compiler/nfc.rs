//! Canonical order, single-codepoint exclusions and unblocked composition.
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
#[derive(Default)]
struct Data {
    excluded: HashSet<u32>,
    class: HashMap<u32, u32>,
    pair: HashSet<(u32, u32)>,
}
static DATA: LazyLock<Data> = LazyLock::new(|| {
    let mut data = Data::default();
    for line in include_str!("nfc.txt").lines().skip(1) {
        let nums = line
            .split_whitespace()
            .map(|s| s.parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        match nums.as_slice() {
            [c] => {
                data.excluded.insert(*c);
            }
            [c, n] => {
                data.class.insert(*c, *n);
            }
            [a, b, _] => {
                data.pair.insert((*a, *b));
            }
            _ => unreachable!(),
        }
    }
    data
});
fn composes(a: u32, b: u32) -> bool {
    DATA.pair.contains(&(a, b))
        || ((0x1100..0x1113).contains(&a) && (0x1161..0x1176).contains(&b))
        || ((0xac00..0xd7a4).contains(&a)
            && (a - 0xac00).is_multiple_of(28)
            && (0x11a8..0x11c3).contains(&b))
}
pub fn valid(text: &str) -> bool {
    let mut starter = 0;
    let mut last = 0;
    for c in text.chars() {
        if c == '\u{feff}' || c.is_control() && !matches!(c, '\t' | '\n') {
            return false;
        }
        let n = u32::from(c);
        let class = DATA.class.get(&n).copied().unwrap_or_default();
        if DATA.excluded.contains(&n)
            || class != 0 && last > class
            || (last == 0 || last < class) && composes(starter, n)
        {
            return false;
        }
        if class == 0 {
            starter = n;
        }
        last = class;
    }
    true
}

#[test]
fn precomposed_starters_respect_lower_combining_marks() {
    assert!(!valid("é\u{323}"));
    assert!(valid("ẹ\u{301}"));
    assert!(valid("한글"));
    assert!(!valid("\u{1100}\u{1161}"));
}
