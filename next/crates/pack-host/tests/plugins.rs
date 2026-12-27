use actor_contract::EffectClass;
use anyhow::Result;
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path, time::Duration};

fn input(id: &str) -> Vec<u8> {
    json!({"input_id":id,"now_ms":0,"input":{"tag":"message","payload":"original text"},"state":"opaque"}).to_string().into_bytes()
}

fn samples() -> [Sample; 1] {
    [Sample {
        input: input("probe"),
        answer: br#"{"state":"ready","log":[],"messages":[],"timers":[],"effects":[]}"#.to_vec(),
    }]
}

fn directory(path: &Path, id: &str, version: &str, contract: &str, rights: &[&str]) -> Result<()> {
    fs::create_dir_all(path)?;
    let manifest = json!({"id":id,"version":version,"actors":["demo"],"contract_version":contract,"requested_rights":rights,"settings_schema":"{}","machine_program":format!("{id}.bin")});
    fs::write(path.join("manifest.json"), manifest.to_string())?;
    let source=r#"
        export function turn(input:{input_id:string}){
            const id=input.input_id;
            if(id==="timeout") while(true){}
            if(id==="refused") return {refused:true};
            if(id==="large") return {state:"x".repeat(512)};
            const effects=id==="request"?[{effect_id:"e1",kind:"publish",class:"lookup",payload:"data"}]:[];
            return {state:id==="probe"?"ready":"VERSION",log:[],messages:[],timers:[],effects};
        }"#.replace("VERSION",version);
    fs::write(path.join("index.ts"), source)?;
    Ok(())
}

async fn install(c: &Catalog, dir: Directory, expected: Option<&str>) -> Result<String> {
    let digest = dir.digest().to_owned();
    let runtime = Runtime::pinned()
        .await?
        .with_rights(BTreeMap::from([("publish".into(), EffectClass::Lookup)]));
    let limits = Limits {
        bytes: 256,
        deadline: Duration::from_millis(700),
        ..Limits::default()
    };
    c.install(dir, &digest, expected, runtime, limits, &samples())
        .await?;
    Ok(digest)
}

#[tokio::test]
async fn admission_checks_content_contract_and_grants() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    directory(path, "third", "one", "2", &[])?;
    assert!(Directory::read(path).is_err());
    directory(path, "third", "one", "1", &["other"])?;
    assert!(
        install(&catalog, Directory::read(path)?, None)
            .await
            .is_err()
    );
    directory(path, "third", "one", "1", &[])?;
    let approved = Directory::read(path)?;
    let digest = approved.digest().to_owned();
    fs::write(path.join("index.ts"), "export function turn(){return null}")?;
    let changed = Directory::read(path)?;
    assert_ne!(digest, changed.digest());
    let err = catalog
        .install(
            changed,
            &digest,
            None,
            Runtime::pinned().await?,
            Limits::default(),
            &samples(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unapproved"));
    install(&catalog, approved, None).await?;
    let pin = catalog.pin("third")?;
    assert!(pin.turn("other", &input("live")).await.is_err());
    assert!(
        pin.turn("demo", &input("request"))
            .await
            .unwrap_err()
            .to_string()
            .contains("no grant")
    );
    Ok(())
}

#[tokio::test]
async fn changes_are_local_and_only_between_turns() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    for id in ["first", "second", "third"] {
        directory(path, id, "one", "1", &["publish"])?;
        install(&catalog, Directory::read(path)?, None).await?;
    }
    let other = catalog.pin("first")?;
    let active = catalog.pin("third")?;
    assert_eq!(
        active.manifest().machine_program.as_deref(),
        Some("third.bin")
    );
    let old = active.digest().to_owned();
    let earlier = Directory::read(path)?;
    directory(path, "third", "two", "1", &["publish"])?;
    assert!(
        install(&catalog, Directory::read(path)?, Some(&old))
            .await
            .is_err()
    );
    assert!(catalog.remove("third", &old).is_err());
    assert_eq!(active.turn("demo", &input("first")).await?.state, "one");
    drop(active);
    let (changed, answer) = tokio::join!(
        install(&catalog, Directory::read(path)?, Some(&old)),
        async { other.turn("demo", &input("request")).await }
    );
    let new = changed?;
    assert_eq!(answer?.effects.len(), 1);
    assert_eq!(
        catalog
            .pin("third")?
            .turn("demo", &input("second"))
            .await?
            .state,
        "two"
    );
    assert!(catalog.remove("third", &old).is_err());
    assert_eq!(install(&catalog, earlier, Some(&new)).await?, old);
    assert_eq!(
        catalog
            .pin("third")?
            .turn("demo", &input("again"))
            .await?
            .state,
        "one"
    );
    assert_eq!(other.turn("demo", &input("live")).await?.state, "one");
    Ok(())
}

// Native fixture only. A proposal's state never settles a durable attempt.
struct Accepted {
    digest: String,
    input: Vec<u8>,
    attempt: Option<&'static str>,
}
impl Accepted {
    fn visible(&self) -> (&str, &[u8]) {
        (self.attempt.unwrap_or("waiting"), &self.input)
    }
}

#[tokio::test]
async fn native_items_remain_visible_without_a_pack() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let catalog = Catalog::default();
    for id in ["first", "second", "third"] {
        let path = dir.path().join(id);
        directory(&path, id, "one", "1", &[])?;
        install(&catalog, Directory::read(&path)?, None).await?;
    }
    let pin = catalog.pin("third")?;
    let digest = pin.digest().to_owned();
    assert_eq!(pin.manifest().machine_program.as_deref(), Some("third.bin"));
    let cases = [
        ("refused", None, "waiting"),
        ("large", Some("delivered"), "delivered"),
        ("timeout", Some("unknown"), "unknown"),
    ];
    let items = cases.map(|(id, attempt, _)| Accepted {
        digest: pin.digest().to_owned(),
        input: input(id),
        attempt,
    });
    for (i, item) in items.iter().enumerate() {
        if i == 2 {
            pin.restart().await?;
        }
        let err = pin.turn("demo", &item.input).await.unwrap_err();
        assert!(
            err.to_string()
                .contains(["refused", "oversized", "timeout"][i]),
            "{err}"
        );
        assert_eq!(item.visible(), (cases[i].2, input(cases[i].0).as_slice()));
    }
    drop(pin);
    catalog.remove("third", &digest)?;
    fs::remove_dir_all(dir.path().join("third"))?;
    assert!(catalog.pin("third").is_err());
    assert_eq!(
        catalog
            .pin("first")?
            .turn("demo", &input("next"))
            .await?
            .state,
        "one"
    );
    for (item, (id, _, state)) in items.iter().zip(cases) {
        assert_eq!(item.digest, digest);
        assert_eq!(item.visible(), (state, input(id).as_slice()));
    }
    Ok(())
}

#[tokio::test]
async fn external_program_uses_only_its_directory() -> Result<()> {
    let catalog = Catalog::default();
    let dir = tempfile::tempdir()?;
    for id in ["a", "b", "c"] {
        let path = dir.path().join(id);
        fs::create_dir(&path)?;
        let manifest = json!({"id":id,"version":"1","contract_version":"1","requested_rights":[],
            "settings_schema":"{}","actors":[],"machine_program":format!("{id}.bin")});
        fs::write(path.join("manifest.json"), manifest.to_string())?;
        let directory = Directory::read(&path)?;
        let digest = directory.digest().to_owned();
        catalog
            .install(
                directory,
                &digest,
                None,
                Runtime::pinned().await?,
                Limits::default(),
                &[],
            )
            .await?;
    }
    let pin = catalog.pin("c")?;
    assert_eq!(pin.manifest().machine_program.as_deref(), Some("c.bin"));
    assert!(pin.turn("demo", &input("live")).await.is_err());
    let digest = pin.digest().to_owned();
    drop(pin);
    catalog.remove("c", &digest)?;
    assert!(catalog.pin("c").is_err());
    assert_eq!(
        catalog.pin("b")?.manifest().machine_program.as_deref(),
        Some("b.bin")
    );
    Ok(())
}
