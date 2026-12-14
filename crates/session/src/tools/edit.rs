use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{json, Tool, ToolContext, ToolOutput};
use serde_json::Value;

pub struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }
    fn description(&self) -> &str {
        "Performs an exact string replacement in an existing file. old_string must match exactly once (unless replace_all). Fails if the match is not found or is ambiguous."
    }
    fn parameters(&self) -> Value {
        let mut props = serde_json::Map::new();
        props.insert("path".into(), json::prop_str("Path of the file to edit."));
        props.insert(
            "old_string".into(),
            json::prop_str("The exact text to replace."),
        );
        props.insert("new_string".into(), json::prop_str("The replacement text."));
        props.insert("replace_all".into(), serde_json::json!({ "type": "boolean", "description": "Replace every occurrence. Default false." }));
        json::object_schema(Value::Object(props), &["path", "old_string", "new_string"])
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        execute_as(input, ctx, None).await
    }
}

pub(crate) async fn execute_as(
    input: Value,
    ctx: &ToolContext,
    run_as: Option<&opencoder_core::platform::RunAsIdentity>,
) -> Result<ToolOutput> {
    let path = input.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let old_string = input
        .get("old_string")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let new_string = input
        .get("new_string")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let replace_all = input
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let full = super::read::resolve(ctx, path);
    let out = super::fs_identity::run_as_fs(run_as.cloned(), move || -> ToolOutput {
        let content = match std::fs::read_to_string(&full) {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("edit {}: {e}", full.display())),
        };
        let count = content.matches(&old_string).count();
        if count == 0 {
            return ToolOutput::err("old_string not found in file");
        }
        if count > 1 && !replace_all {
            return ToolOutput::err(format!(
                "old_string matched {count} times; provide more context or pass replace_all: true"
            ));
        }
        let updated = if replace_all {
            content.replace(&old_string, &new_string)
        } else {
            content.replacen(&old_string, &new_string, 1)
        };
        match std::fs::write(&full, updated) {
            Ok(()) => ToolOutput::ok(format!(
                "edited {} ({count} replacement(s))",
                full.display()
            )),
            Err(e) => ToolOutput::err(format!("write {}: {e}", full.display())),
        }
    })
    .await?;
    Ok(out)
}
