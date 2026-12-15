//! Downloads from links, with a stand-in for yt-dlp.

#![cfg(unix)]

mod common;

use std::fs;

use common::Server;
use serde_json::json;

/// Downloads finishing at the same moment used to fail with "database is
/// locked", after their file was already in the library.
#[test]
fn downloads_finishing_together_all_land() {
    const COUNT: usize = 40;
    let dir = std::env::temp_dir().join(format!("hoard-imports-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // Not a video: probing it fails quickly, which keeps the writes close together.
    let clip = dir.join("clip.mp4");
    fs::write(&clip, b"not a video").unwrap();
    let bin = common::fake_ytdlp(&dir, &clip);

    let s = Server::start_with(&[("HOARD_YTDLP_BIN", &bin), ("HOARD_DOWNLOADS", "8")]);
    s.processed(3);
    let urls: Vec<String> = (0..COUNT).map(|i| format!("https://example.com/clip{i}")).collect();
    let batch = s.post("/api/import", json!({ "urls": urls }));
    let batch = format!("/api/import/{}", batch["batchId"].as_str().unwrap());

    let jobs = || s.json(&batch)["jobs"].as_array().unwrap().clone();
    s.wait("the downloads", || jobs().iter().all(|j| j["state"] == "done" || j["state"] == "failed"));
    let errors: Vec<_> = jobs().iter().filter_map(|j| j["error"].as_str().map(String::from)).collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(s.media("").len(), 3 + COUNT);
    fs::remove_dir_all(&dir).unwrap();
}
