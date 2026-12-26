use std::path::Path;
/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_catalog_tables() {
    const TABLES: [&str; 10] = [
        "agents",
        "agent_revisions",
        "agent_replacements",
        "routes",
        "policy_profiles",
        "skills",
        "mcp_servers",
        "agent_policy_profiles",
        "agent_skills",
        "agent_mcp_servers",
    ];
    fn names(text: &str) -> bool {
        ["FROM ", "INTO ", "UPDATE ", "JOIN "].iter().any(|word| {
            text.split(word).skip(1).any(|rest| {
                let any = rest.starts_with("{table}") || rest.starts_with("agent_{table}");
                any && text.contains("policy_profiles")
                    || TABLES.iter().any(|table| {
                        rest.strip_prefix(table).is_some_and(|after| {
                            !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                        })
                    })
            })
        })
    }
    fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, root, found);
            } else if path.extension().is_some_and(|kind| kind == "rs")
                && names(&std::fs::read_to_string(&path).unwrap())
            {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push(name.into_owned());
            }
        }
    }
    let root = super::store_src();
    let mut found = Vec::new();
    scan(&root, &root, &mut found);
    found.sort();
    assert_eq!(
        found,
        [
            // Reads for the shadow of the admission actor.
            "store/admission_shadow.rs",
            "store/agents.rs",
            "store/agents/replacement.rs",
            "store/agents/sequence.rs",
            "store/agents/sequence/neighbours.rs",
            // The reads outside a change, but for those named here.
            "store/agents/source.rs",
            "store/agents/stable.rs",
            // The target of a binding.
            "store/p10_management/profiles.rs",
            "store/p10_management/tests.rs",
            "store/policy_profiles/catalog.rs",
            "store/policy_profiles/defaults.rs",
            "store/policy_profiles/fence.rs",
            "store/policy_profiles/pins.rs",
            "store/policy_profiles/registry.rs",
            "store/portolan.rs",
            "store/portolan/baseline.rs",
            "store/portolan/routes.rs",
            "store/quota_admission/tests.rs",
            // The revision that a new session is bound to.
            "store/session_agents.rs",
            "store/storage_contract_tests/binding_readers.rs",
            // The agent that a shortlist or a tool grant is for.
            "store/supply.rs",
            // Checks that Main has each shortlisted agent revision before a Supply restore choice.
            "store/supply/home/rows.rs",
            // Seeds the agent that its rows are for.
            "store/supply/home/tests.rs",
            "store/supply/tool_grants.rs",
        ]
    );
}
