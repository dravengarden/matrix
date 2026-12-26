/// The files of this crate whose text is `wanted`.
pub(super) fn files(root: &std::path::Path, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut open = vec![root.to_owned()];
    let mut found = Vec::new();
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|kind| kind == "rs")
                && wanted(&std::fs::read_to_string(&path).unwrap())
            {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push(name.into_owned());
            }
        }
    }
    found.sort();
    found
}
