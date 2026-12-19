//! Read a local raster image file and return it inline so the vision model can
//! visually inspect it. Supports PNG, JPEG, GIF, and WebP (validated by magic
//! bytes so non-image or SVG files never poison the model transcript).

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
        "Read a local raster image (png/jpg/gif/webp) for visual inspection. \
         Render SVG/HTML to PNG/JPEG/WebP/GIF first."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Local image path (relative to working directory or absolute)."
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
    let path = input
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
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
                if bytes.is_empty() {
                    return ToolOutput::err(format!(
                        "view_image {}: image file is empty",
                        full.display()
                    ));
                }
                match super::image_data::encode_raster_data_uri(&bytes) {
                    Ok((mime, data_uri)) => {
                        let kb = bytes.len() as f64 / 1024.0;
                        let summary = match super::image_data::parse_image_dimensions(&bytes, mime)
                        {
                            Some((w, h)) => format!(
                                "Loaded image: {} ({mime}, {w}x{h}, {kb:.1} KiB)",
                                full.display()
                            ),
                            None => {
                                format!("Loaded image: {} ({mime}, {kb:.1} KiB)", full.display())
                            }
                        };
                        ToolOutput::ok_with_images(summary, vec![data_uri])
                    }
                    Err(super::image_data::RasterImageError::Svg) => ToolOutput::err(format!(
                        "view_image {}: SVG files cannot be viewed directly; render it to \
                         PNG/JPEG/WebP/GIF first and call view_image on the rendered image",
                        full.display()
                    )),
                    Err(super::image_data::RasterImageError::Unsupported) => {
                        ToolOutput::err(format!(
                            "view_image {}: unsupported or unrecognized image format \
                             (expected PNG, JPEG, GIF, or WebP)",
                            full.display()
                        ))
                    }
                }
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

    #[tokio::test]
    async fn whitespace_only_path_returns_error_output() {
        let dir = tempfile::tempdir().unwrap();
        let tool = ViewImageTool;
        let out = tool
            .execute(json!({ "path": "   " }), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();
        assert!(out.is_error, "whitespace path must be an error");
        assert!(out.images.is_empty());
    }

    #[tokio::test]
    async fn rejects_svg_with_rasterize_hint_and_no_images() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pelican.svg"),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\"></svg>",
        )
        .unwrap();
        let tool = ViewImageTool;
        let out = tool
            .execute(
                json!({ "path": "pelican.svg" }),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(out.is_error, "svg must be rejected: {}", out.content);
        assert!(
            out.content.contains("SVG") && out.content.contains("PNG"),
            "error should guide rasterization: {}",
            out.content
        );
        assert!(
            out.images.is_empty(),
            "rejected svg must not attach fake image_url"
        );
    }

    #[tokio::test]
    async fn rejects_non_image_and_bmp_files_without_attaching_images() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"hello world").unwrap();
        std::fs::write(dir.path().join("legacy.bmp"), b"BM\x00\x00\x00\x00").unwrap();
        let tool = ViewImageTool;

        for name in ["notes.txt", "legacy.bmp"] {
            let out = tool
                .execute(json!({ "path": name }), &ctx(dir.path().to_path_buf()))
                .await
                .unwrap();
            assert!(out.is_error, "{name} must be rejected: {}", out.content);
            assert!(
                out.content.contains("unsupported"),
                "expected unsupported format error for {name}, got: {}",
                out.content
            );
            assert!(out.images.is_empty(), "{name} must attach no images");
        }
    }

    #[tokio::test]
    async fn reports_dimensions_and_mime_for_png_with_ihdr_size() {
        let dir = tempfile::tempdir().unwrap();
        let mut png = PNG_BYTES.to_vec();
        png.extend_from_slice(&320u32.to_be_bytes());
        png.extend_from_slice(&240u32.to_be_bytes());
        std::fs::write(dir.path().join("sized.png"), &png).unwrap();

        let tool = ViewImageTool;
        let out = tool
            .execute(
                json!({ "path": "sized.png" }),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(!out.is_error, "unexpected error: {}", out.content);
        assert!(
            out.content.contains("image/png, 320x240"),
            "expected mime and dimensions in summary, got: {}",
            out.content
        );
        assert_eq!(out.images.len(), 1);
    }
}
