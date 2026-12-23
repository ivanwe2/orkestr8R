use orkestr8r::agents::{self, Change, RULES};
use serde_json::json;

#[test]
fn the_rules_ask_where_something_is() {
    assert!(
        RULES
            .contains("Ask where something is (`ork_ask` with no paths): you get the exact lines."),
        "{RULES}"
    );
    assert!(
        !RULES.contains("Ask about big files"),
        "the old rule is still there: {RULES}"
    );
}

#[test]
fn put_block_appends_then_replaces_in_place() {
    let first = agents::put_block("# Notes\n", "rules");
    assert_eq!(
        first,
        "# Notes\n\n<!-- orkestr8r:begin -->\nrules\n<!-- orkestr8r:end -->\n"
    );
    let second = agents::put_block(&first, "new rules");
    assert_eq!(
        second,
        "# Notes\n\n<!-- orkestr8r:begin -->\nnew rules\n<!-- orkestr8r:end -->\n"
    );
    let third = agents::put_block(&second, "new rules");
    assert_eq!(third, second);
    let with_after = agents::put_block(
        "# Notes\n\n<!-- orkestr8r:begin -->\nrules\n<!-- orkestr8r:end -->\nafter\n",
        "new rules",
    );
    assert_eq!(
        with_after,
        "# Notes\n\n<!-- orkestr8r:begin -->\nnew rules\n<!-- orkestr8r:end -->\nafter\n"
    );
}

#[test]
fn set_json_entry_creates_and_keeps() {
    let value = json!({"command": "ork", "args": ["mcp"]});
    let out = agents::set_json_entry(
        r#"{"theme": "dark"}"#,
        &["mcpServers", "ork"],
        value.clone(),
    )
    .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(parsed["theme"], json!("dark"));
    assert_eq!(parsed["mcpServers"]["ork"], value);
    let empty =
        agents::set_json_entry("", &["mcpServers", "ork"], json!({"command": "ork"})).unwrap();
    let parsed_empty: serde_json::Value = serde_json::from_str(&empty).unwrap();
    assert!(parsed_empty.is_object());
    let again = agents::set_json_entry(&out, &["mcpServers", "ork"], value).unwrap();
    assert_eq!(again, out);
}

#[test]
fn set_json_entry_refuses_what_it_cannot_edit() {
    assert!(agents::set_json_entry("not json", &["a"], json!(1)).is_err());
    assert!(agents::set_json_entry("[1, 2]", &["a"], json!(1)).is_err());
    assert!(
        agents::set_json_entry(r#"{"mcpServers": 3}"#, &["mcpServers", "ork"], json!(1)).is_err()
    );
}

#[test]
fn put_toml_table_appends_then_replaces() {
    let base = "model = \"x\"\n\n[other]\na = 1\n";
    let first = agents::put_toml_table(
        base,
        "[mcp_servers.ork]",
        "command = \"ork\"\nargs = [\"mcp\"]",
    );
    assert_eq!(
        first,
        "model = \"x\"\n\n[other]\na = 1\n\n[mcp_servers.ork]\ncommand = \"ork\"\nargs = [\"mcp\"]\n"
    );
    let second = agents::put_toml_table(&first, "[mcp_servers.ork]", "command = \"other\"");
    assert_eq!(
        second,
        "model = \"x\"\n\n[other]\na = 1\n\n[mcp_servers.ork]\ncommand = \"other\"\n"
    );
    let middle = agents::put_toml_table("[a]\nx = 1\n\n[b]\ny = 2\n", "[a]", "new = true");
    assert_eq!(middle, "[a]\nnew = true\n\n[b]\ny = 2\n");
    let again = agents::put_toml_table(&second, "[mcp_servers.ork]", "command = \"other\"");
    assert_eq!(again, second);
}

#[test]
fn write_with_backup_backs_up_and_reports() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ork.json");
    assert_eq!(
        agents::write_with_backup(&path, "one\n").unwrap(),
        Change::Created
    );
    assert!(!dir.path().join("ork.json.ork-backup").exists());
    assert_eq!(
        agents::write_with_backup(&path, "two\n").unwrap(),
        Change::Updated
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ork.json.ork-backup")).unwrap(),
        "one\n"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
    assert_eq!(
        agents::write_with_backup(&path, "two\n").unwrap(),
        Change::Unchanged
    );
}
