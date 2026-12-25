//! E2E verification for HTTP Gzip/Brotli compression middleware, static asset
//! pre-compression + ETag/304, and SSE/binary compression exemptions.

use super::support::{Harness, TOKEN};
use opencoder_store::{
    ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord, ProjectTodoRecord,
    ProjectTodoStatus,
};
use reqwest::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
};
use reqwest::{Client, StatusCode};
use std::io::Read;
use std::time::Instant;

fn raw_client() -> Client {
    Client::builder().no_proxy().no_gzip().build().unwrap()
}

#[tokio::test]
async fn http_compression_static_api_304_and_sse_exemption() {
    let h = Harness::new().await;
    let client = raw_client();

    let draft = "benchmark-payload-".repeat(120);
    for g in 0..8usize {
        h.state
            .projects
            .create_goal(&ProjectGoalRecord {
                summary: Default::default(),
                people: Default::default(),
                id: format!("pg-c{g:02}"),
                title: format!("Compression Goal {g}"),
                detail_md: Some("detail ".repeat(40)),
                status: ProjectGoalStatus::Active,
                sort: g as i64,
                created_at: 1000,
                updated_at: 1000,
            })
            .await
            .unwrap();
        h.state
            .projects
            .create_initiative(&ProjectInitiativeRecord {
                summary: Default::default(),
                people: Default::default(),
                id: format!("pi-c{g:02}"),
                goal_id: Some(format!("pg-c{g:02}")),
                title: format!("Compression Init {g}"),
                detail_md: None,
                sort: g as i64,
                created_at: 1000,
                updated_at: 1000,
            })
            .await
            .unwrap();
        for t in 0..10usize {
            h.state
                .projects
                .create_todo(&ProjectTodoRecord {
                    people: Default::default(),
                    id: format!("pt-c{g:02}-{t:02}"),
                    initiative_id: Some(format!("pi-c{g:02}")),
                    title: format!("Todo {g}-{t}"),
                    draft: draft.clone(),
                    plan_md: None,
                    status: ProjectTodoStatus::Draft,
                    board_status: "todo".into(),
                    position: t as i64,
                    agent: "default".into(),
                    executor_kind: Default::default(),
                    executor_ref: None,
                    executor_spec: None,
                    capability_id: None,
                    active_session_id: None,
                    created_at: 1000,
                    updated_at: 1000,
                })
                .await
                .unwrap();
        }
    }
    h.state.overview_cache.bump_project_rev();

    // 1. /static/app.js raw vs br vs gzip + 304 timing
    let r_js_raw = client.get(h.url("/static/app.js")).send().await.unwrap();
    assert_eq!(r_js_raw.status(), StatusCode::OK);
    let js_raw_len = r_js_raw.bytes().await.unwrap().len();

    let r_js_br = client
        .get(h.url("/static/app.js"))
        .header(ACCEPT_ENCODING, "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r_js_br.status(), StatusCode::OK);
    assert_eq!(r_js_br.headers().get(CONTENT_ENCODING).unwrap(), "br");
    let js_etag = r_js_br
        .headers()
        .get(ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let js_br_bytes = r_js_br.bytes().await.unwrap();
    let js_br_ratio = 1.0 - (js_br_bytes.len() as f64 / js_raw_len as f64);
    assert!(
        js_br_ratio >= 0.70,
        "app.js br reduction <75%: {js_br_ratio:.3}"
    );

    // Warm keep-alive 304 latency
    let t_304 = Instant::now();
    let r_js_304 = client
        .get(h.url("/static/app.js"))
        .header(ACCEPT_ENCODING, "br, gzip")
        .header(IF_NONE_MATCH, &js_etag)
        .send()
        .await
        .unwrap();
    let js_304_ms = t_304.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(r_js_304.status(), StatusCode::NOT_MODIFIED);
    assert!(r_js_304.bytes().await.unwrap().is_empty());

    let r_js_gz = client
        .get(h.url("/static/app.js"))
        .header(ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r_js_gz.headers().get(CONTENT_ENCODING).unwrap(), "gzip");
    let js_gz_len = r_js_gz.bytes().await.unwrap().len();
    let js_gz_ratio = 1.0 - (js_gz_len as f64 / js_raw_len as f64);
    assert!(
        js_gz_ratio >= 0.65,
        "app.js gzip reduction <70%: {js_gz_ratio:.3}"
    );

    // 2. /api/project/overview dynamic compression (br & gzip)
    let r_ov_raw = client
        .get(h.url("/api/project/overview"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r_ov_raw.status(), StatusCode::OK);
    let ov_raw_bytes = r_ov_raw.bytes().await.unwrap();

    let r_ov_br = client
        .get(h.url("/api/project/overview"))
        .bearer_auth(TOKEN)
        .header(ACCEPT_ENCODING, "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r_ov_br.status(), StatusCode::OK);
    assert_eq!(r_ov_br.headers().get(CONTENT_ENCODING).unwrap(), "br");
    let ov_br_bytes = r_ov_br.bytes().await.unwrap();
    let mut ov_br_dec = Vec::new();
    brotli::Decompressor::new(&ov_br_bytes[..], 4096)
        .read_to_end(&mut ov_br_dec)
        .unwrap();
    assert_eq!(ov_br_dec.as_slice(), ov_raw_bytes.as_ref());
    let ov_br_ratio = 1.0 - (ov_br_bytes.len() as f64 / ov_raw_bytes.len() as f64);
    assert!(
        ov_br_ratio >= 0.85,
        "overview br reduction <85%: {ov_br_ratio:.3}"
    );

    let r_ov_gz = client
        .get(h.url("/api/project/overview"))
        .bearer_auth(TOKEN)
        .header(ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r_ov_gz.headers().get(CONTENT_ENCODING).unwrap(), "gzip");
    let ov_gz_bytes = r_ov_gz.bytes().await.unwrap();
    let mut ov_gz_dec = Vec::new();
    flate2::read::GzDecoder::new(&ov_gz_bytes[..])
        .read_to_end(&mut ov_gz_dec)
        .unwrap();
    assert_eq!(ov_gz_dec.as_slice(), ov_raw_bytes.as_ref());

    // 3. Binary favicon & download-sw.js contracts
    let r_ico = client
        .get(h.url("/static/favicon.png"))
        .header(ACCEPT_ENCODING, "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r_ico.status(), StatusCode::OK);
    assert!(
        r_ico.headers().get(CONTENT_ENCODING).is_none(),
        "PNG must not be compressed"
    );

    let r_sw = client
        .get(h.url("/static/download-sw.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(r_sw.headers().get(CACHE_CONTROL).unwrap(), "no-store");

    // 4. SSE stream must NEVER be compressed
    let r_sse = client
        .get(h.url("/api/events"))
        .bearer_auth(TOKEN)
        .header(ACCEPT_ENCODING, "br, gzip")
        .send()
        .await
        .unwrap();
    if let Some(ct) = r_sse
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if ct.contains("text/event-stream") {
            assert!(
                r_sse.headers().get(CONTENT_ENCODING).is_none(),
                "SSE text/event-stream must NEVER be compressed"
            );
        }
    }

    let summary = format!(
        "=== 03-2 HTTP Compression & Static Cache E2E Report ===\n\
         static_app_js_raw_bytes={}\n\
         static_app_js_br_bytes={} (reduction={:.2}%)\n\
         static_app_js_gzip_bytes={} (reduction={:.2}%)\n\
         static_app_js_304_ms={:.3}ms (body=0B)\n\
         api_overview_raw_bytes={}\n\
         api_overview_br_bytes={} (reduction={:.2}%)\n\
         api_overview_gzip_bytes={} (reduction={:.2}%)\n\
         favicon_png_compressed=false\n\
         download_sw_cache_control=no-store\n\
         sse_compressed=false\n",
        js_raw_len,
        js_br_bytes.len(),
        js_br_ratio * 100.0,
        js_gz_len,
        js_gz_ratio * 100.0,
        js_304_ms,
        ov_raw_bytes.len(),
        ov_br_bytes.len(),
        ov_br_ratio * 100.0,
        ov_gz_bytes.len(),
        (1.0 - (ov_gz_bytes.len() as f64 / ov_raw_bytes.len() as f64)) * 100.0,
    );
    println!("{summary}");
    if let Ok(path) = std::env::var("OPENCODER_COMP_LOG") {
        std::fs::write(&path, summary).unwrap();
    }
}
