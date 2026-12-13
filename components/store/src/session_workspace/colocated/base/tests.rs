use super::*;

struct Fixture {
    temp: tempfile::TempDir,
    source: PathBuf,
    root: PathBuf,
    default: String,
    staged: String,
}

impl Fixture {
    async fn new(branch: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let source = dir.join("source");
        let root = dir.join("managed");
        let origin = format!("file://{}/canonical.git", dir.display());
        git_output(dir, ["init", "--bare", "-b", branch, "canonical.git"])
            .await
            .unwrap();
        git_output(dir, ["init", "-b", branch, "parent"])
            .await
            .unwrap();
        let parent = dir.join("parent");
        for args in [
            ["config", "user.name", "Test"],
            ["config", "user.email", "test@example.com"],
        ] {
            git_output(&parent, args).await.unwrap();
        }
        git_output(&parent, ["remote", "add", "origin", &origin])
            .await
            .unwrap();
        let commit = async |value: &str, target: &str| {
            std::fs::write(parent.join("value"), value).unwrap();
            git_output(&parent, ["add", "value"]).await.unwrap();
            git_output(&parent, ["commit", "-m", value]).await.unwrap();
            git_output(&parent, ["push", "origin", &format!("HEAD:{target}")])
                .await
                .unwrap();
            git_output(&parent, ["rev-parse", "HEAD"]).await.unwrap()
        };
        let default = commit("default", &format!("refs/heads/{branch}")).await;
        let staged = commit("unmerged", "refs/staging/parent").await;
        git_output(dir, ["init", "-b", "unborn", "source"])
            .await
            .unwrap();
        git_output(&source, ["remote", "add", "origin", &origin])
            .await
            .unwrap();
        git_output(
            &source,
            ["remote", "add", "mirror", "file:///nonexistent-mirror"],
        )
        .await
        .unwrap();
        Self {
            temp,
            source,
            root,
            default,
            staged,
        }
    }

    async fn child(&self, id: &str, base: &str) -> Result<PreparedWorkspace> {
        prepare_from_base(&self.source, id, &self.root, base).await
    }
}

async fn check_default(branch: &str) {
    let fixture = Fixture::new(branch).await;
    let prepared = prepare(
        PrepareWorkspaceRequest {
            root: fixture.source.display().to_string(),
            session_id: "sess-default".into(),
            ..Default::default()
        },
        &fixture.root,
    )
    .await
    .unwrap();
    assert!(prepared.isolated && prepared.created);
    assert_eq!(prepared.revision, Some(fixture.default));
    assert_eq!(prepared.upstream_ref, Some(format!("refs/heads/{branch}")));
    assert_eq!(
        std::fs::read_to_string(Path::new(&prepared.path).join("value")).unwrap(),
        "default"
    );
}

#[tokio::test]
async fn file_origin_main() {
    check_default("main").await;
}

#[tokio::test]
async fn file_origin_columbus() {
    check_default("columbus").await;
}

#[tokio::test]
async fn staging_and_exact_commit_do_not_require_default_branch() {
    let fixture = Fixture::new("columbus").await;
    let child = fixture
        .child("sess-child", "refs/staging/parent")
        .await
        .unwrap();
    assert_eq!(child.revision.as_ref(), Some(&fixture.staged));
    assert_eq!(child.upstream_ref, None);
    assert_eq!(
        std::fs::read_to_string(Path::new(&child.path).join("value")).unwrap(),
        "unmerged"
    );
    assert!(fixture.child("sess-child", &fixture.default).await.is_err());
    let pinned = fixture
        .child("sess-pinned", &fixture.default)
        .await
        .unwrap();
    assert_eq!(pinned.revision.as_ref(), Some(&fixture.default));
    git_output(
        &fixture.source,
        ["update-ref", "refs/staging/local", &fixture.staged],
    )
    .await
    .unwrap();
    std::fs::rename(
        fixture.temp.path().join("canonical.git"),
        fixture.temp.path().join("offline"),
    )
    .unwrap();
    for (id, base) in [
        ("sess-local", "refs/staging/local"),
        ("sess-oid", fixture.staged.as_str()),
    ] {
        let local = fixture.child(id, base).await.unwrap();
        assert_eq!(local.revision.as_ref(), Some(&fixture.staged));
    }
}

#[tokio::test]
async fn missing_or_invalid_base_never_falls_back() {
    let fixture = Fixture::new("main").await;
    for (base, message) in [
        ("refs/staging/absent", "staging ref is missing"),
        (&"a".repeat(40), "base object is missing"),
        ("refs/staging/../heads/main", "invalid staging ref"),
        ("refs/staging/parent~1", "invalid staging ref"),
        ("refs/heads/main", "full Git commit ID"),
        (&fixture.staged[..12], "full Git commit ID"),
    ] {
        let error = fixture.child("sess-invalid", base).await.unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
        assert!(!fixture.root.join("sess-invalid").exists());
        assert!(
            !git_ref_exists(&fixture.source, "refs/heads/cowboy/sess-invalid")
                .await
                .unwrap()
        );
    }
    assert!(fixture.child("../escape", &fixture.staged).await.is_err());
    let blob = git_output(&fixture.source, ["hash-object", "-w", ".git/config"])
        .await
        .unwrap();
    let error = fixture.child("sess-invalid", &blob).await.unwrap_err();
    assert!(error.to_string().contains("not a commit"));
}
