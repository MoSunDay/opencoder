//! Read a local image file and return it inline so the vision model can
//! visually inspect it. For screenshots, diagrams, charts, photos. Supports
//! png/jpg/jpeg/gif/webp/bmp (and any format sniffable from magic bytes).

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

pub struct ViewImageTool;

#[async_trait]
impl Tool for ViewImageTool {
    fn name(&self) -> &str {
        "view_image"
    }
    fn description(&self) -> &str {
        "Read a local image file (png/jpg/jpeg/gif/webp/bmp) and return it inline \
         so you can visually inspect it. Use for screenshots, diagrams, charts, \
         and photos. The image is sent directly to the model (not as text)."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path to the image file. Relative paths resolve against the working directory."
                }
            },
            "required": ["path"]
        })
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
    if path.is_empty() {
        return Ok(ToolOutput::err("Missing required parameter: path."));
    }
    let full = super::read::resolve(ctx, path);
    let max_bytes = opencoder_core::image_input::MAX_IMAGE_BYTES as u64;
    let out = super::fs_identity::run_as_fs(run_as.cloned(), move || -> ToolOutput {
        let meta = match std::fs::metadata(&full) {
            Ok(meta) => meta,
            Err(e) => return ToolOutput::err(format!("view_image {}: {e}", full.display())),
        };
        if !meta.is_file() {
            return ToolOutput::err(format!("view_image {}: not a regular file", full.display()));
        }
        if meta.len() == 0 {
            return ToolOutput::err(format!(
                "view_image {}: image file is empty",
                full.display()
            ));
        }
        if meta.len() > max_bytes {
            return ToolOutput::err(format!(
                "view_image {}: image exceeds maximum size of {} bytes (got {})",
                full.display(),
                max_bytes,
                meta.len()
            ));
        }
        match std::fs::read(&full) {
            Ok(bytes) => {
                if bytes.len() as u64 > max_bytes {
                    return ToolOutput::err(format!(
                        "view_image {}: image exceeds maximum size of {} bytes (got {})",
                        full.display(),
                        max_bytes,
                        bytes.len()
                    ));
                }
                let data_uri = super::image_data::bytes_to_data_uri(&bytes);
                let kb = bytes.len() as f64 / 1024.0;
                ToolOutput::ok_with_images(
                    format!("Loaded image: {} ({:.1} KiB)", full.display(), kb),
                    vec![data_uri],
                )
            }
            Err(e) => ToolOutput::err(format!("view_image {}: {e}", full.display())),
        }
    })
    .await?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx(workdir: std::path::PathBuf) -> ToolContext {
        ToolContext {
            extra_env: Vec::new(),
            session_id: "test".into(),
            message_id: "test".into(),
            agent: "act".into(),
            working_dir: workdir,
            max_output: 4096,
            proxy: None,
            tools_path: None,
        }
    }

    // 1x1 transparent PNG (smallest valid PNG with IHDR + IDAT + IEND).
    const PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR chunk
    ];

    #[tokio::test]
    async fn returns_image_inline_for_png() {
        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("pixel.png");
        std::fs::write(&img_path, PNG_BYTES).unwrap();

        let tool = ViewImageTool;
        let input = json!({ "path": "pixel.png" });
        let out = tool.execute(input, &ctx(dir.path().to_path_buf())).await;

        let result = out.expect("execute must not error for a readable image");
        assert!(
            !result.is_error,
            "expected success, got: {}",
            result.content
        );
        assert!(
            !result.images.is_empty(),
            "image attachment must be present"
        );
        assert!(
            result.images[0].starts_with("data:image/png;base64,"),
            "expected png data uri, got: {}",
            result.images[0]
        );
    }

    #[tokio::test]
    async fn missing_path_returns_error_output() {
        let dir = tempfile::tempdir().unwrap();
        let tool = ViewImageTool;
        let out = tool
            .execute(json!({}), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();
        assert!(out.is_error, "missing path must be an error");
        assert!(out.images.is_empty(), "error must carry no images");
    }

    #[tokio::test]
    async fn empty_path_returns_error_output() {
        let dir = tempfile::tempdir().unwrap();
        let tool = ViewImageTool;
        let out = tool
            .execute(json!({ "path": "" }), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();
        assert!(out.is_error, "empty path must be an error");
    }

    #[tokio::test]
    async fn nonexistent_path_returns_error_output() {
        let dir = tempfile::tempdir().unwrap();
        let tool = ViewImageTool;
        let out = tool
            .execute(
                json!({ "path": "nope.png" }),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(out.is_error, "nonexistent path must be an error");
        assert!(
            out.content.contains("view_image"),
            "error text should reference the tool: {}",
            out.content
        );
    }

    #[tokio::test]
    async fn oversized_empty_and_directory_paths_return_error_without_reading() {
        let dir = tempfile::tempdir().unwrap();
        let tool = ViewImageTool;

        let empty = dir.path().join("empty.png");
        std::fs::write(&empty, []).unwrap();
        let out = tool
            .execute(
                json!({ "path": "empty.png" }),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("empty"),
            "{}",
            out.content
        );

        let huge = dir.path().join("huge.png");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(opencoder_core::image_input::MAX_IMAGE_BYTES as u64 + 1)
            .unwrap();
        let out = tool
            .execute(
                json!({ "path": "huge.png" }),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("exceeds maximum size"),
            "{}",
            out.content
        );
        assert!(out.images.is_empty());

        let subdir = dir.path().join("folder");
        std::fs::create_dir(&subdir).unwrap();
        let out = tool
            .execute(json!({ "path": "folder" }), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("not a regular file"),
            "{}",
            out.content
        );
    }
}
