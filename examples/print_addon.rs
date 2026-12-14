//! Print the settings the Claude Code add-on installs into an empty file.
fn main() {
    let settings = ridge::agent::claude_addon::install(serde_json::json!({})).expect("installs");
    println!("{}", serde_json::to_string_pretty(&settings).expect("json"));
}
