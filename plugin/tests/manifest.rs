//! The host's own manifest validation, so a shape Fliks refuses fails here and not at install.

use serde_json::Value;

fn template() -> Value {
    serde_json::from_str(include_str!("../plugin.template.json")).unwrap()
}

#[test]
fn template_passes_the_host_validation() {
    fliks_plugin_manifest::manifest::validate_shape(&template()).unwrap();
}

#[test]
fn template_matches_the_crate() {
    let t = template();
    assert_eq!(t["id"], "aniworld.requests");
    assert_eq!(t["pluginApi"], 3);
    assert_eq!(t["runtime"], "wasm");
    assert_eq!(t["network"]["internal"], true, "the Downloader runs in the local network");
    assert!(t["scopes"].to_string().contains("config:rw"));
}
