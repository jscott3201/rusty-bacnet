//! A saved `[mcp.plan]` that names a property by a spelling a later
//! addendum replaced fails to load, and the error gives the new spelling
//! (#2848). The old spelling is not accepted.

use super::mcp::{McpChoice, McpPlan};
use super::store::Store;
use super::{McpSection, Profile};

/// A profile whose plan lets writes through to `property`.
fn planned(property: &str) -> Profile {
    let section = McpSection {
        mcp_writes: McpChoice::Elicit,
        plan: Some(McpPlan {
            devices: vec!["1201".into()],
            properties: vec![property.into()],
            priority_min: 8,
            priority_max: 16,
            max_writes: 5,
            hours: 1,
            reason: None,
        }),
        ..McpSection::default()
    };
    Profile {
        mcp: Some(Box::new(section)),
        ..Profile::default()
    }
}

#[test]
fn a_plan_naming_an_old_property_spelling_fails_to_load_with_the_new_one() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    for (at, (old, new)) in [
        ("max-master", "max-manager"),
        ("auto-slave-discovery", "auto-subordinate-discovery"),
        (
            "manual-slave-address-binding",
            "manual-subordinate-address-binding",
        ),
        ("slave-address-binding", "subordinate-address-binding"),
        ("slave-proxy-enable", "subordinate-proxy-enable"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("site{at}");
        store.save(&name, &planned(new), true).unwrap();
        let loaded = store.load(&name).unwrap();
        let plan = loaded.mcp.unwrap().plan.unwrap();
        assert_eq!(plan.properties, [new], "the new spelling round-trips");
        assert_eq!(plan.parsed().unwrap().1.len(), 1);

        let path = root.path().join(format!("profiles/{name}.toml"));
        let text = std::fs::read_to_string(&path).unwrap();
        let quoted = format!("\"{new}\"");
        assert_eq!(text.matches(&quoted).count(), 1, "{text}");
        std::fs::write(&path, text.replace(&quoted, &format!("\"{old}\""))).unwrap();
        let error = store.load(&name).unwrap_err();
        assert_eq!(
            error,
            format!(
                "invalid profile {name}: [mcp.plan] properties: unknown property: '{old}'; \
                 it is now '{new}'"
            )
        );
    }
}

/// A name that never was a property gets the parser's plain refusal, with
/// no hint.
#[test]
fn a_plan_naming_no_property_fails_to_load_without_a_hint() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    store.save("site", &planned("present-value"), true).unwrap();
    let path = root.path().join("profiles/site.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"present-value\"", "\"x\"")).unwrap();
    assert_eq!(
        store.load("site").unwrap_err(),
        "invalid profile site: [mcp.plan] properties: unknown property: 'x'"
    );
}
