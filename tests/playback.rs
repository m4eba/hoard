//! Downloads in HEVC get an H.264 copy to play, and keep their original.

#![cfg(unix)]

mod common;

use std::{fs, path::Path, process::Command};

use common::Server;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

fn hevc(out: &Path) {
    let ok = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=320x180:rate=10:duration=2"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
        .args(["-c:v", "libx265", "-x265-params", "log-level=error", "-tag:v", "hvc1", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-shortest"])
        .arg(out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

fn codecs(file: &Path) -> String {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn hevc_downloads_get_a_copy_to_play() {
    let dir = std::env::temp_dir().join(format!("hoard-playback-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp4");
    hevc(&clip);
    let bin = common::fake_ytdlp(&dir, &clip);

    let s = Server::start_with(&[("HOARD_YTDLP_BIN", &bin)]);
    s.processed(3);
    // One found by a scan, which is left alone.
    fs::copy(&clip, s.lib.join("scanned.mp4")).unwrap();
    s.post(&format!("/api/roots/{}/scan", s.root_id()), json!(null));
    s.processed(4);

    s.post("/api/import", json!({ "urls": ["https://example.com/dance"] }));
    s.processed(5);
    let id = s.by_name("dance.mp4")["id"].as_i64().unwrap();
    let detail = || -> Value { s.json(&format!("/api/media/{id}")) };
    s.wait("the copy", || detail()["playUrl"] == format!("/p/{id}"));

    let save = |url: &str| {
        let file = dir.join("served.mp4");
        fs::write(&file, s.get(url).bytes().unwrap()).unwrap();
        codecs(&file)
    };
    assert_eq!(detail()["videoCodec"], "hevc");
    assert_eq!(save(&format!("/p/{id}")), "h264 aac");
    let part = s.request(Method::GET, &format!("/p/{id}")).header("Range", "bytes=0-99").send().unwrap();
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);

    // The original is what it was, on disk and as the download.
    assert_eq!(fs::read(s.lib.join("dance.mp4")).unwrap(), fs::read(&clip).unwrap());
    assert_eq!(s.get(&format!("/f/{id}")).bytes().unwrap(), fs::read(&clip).unwrap());

    let scanned = s.by_name("scanned.mp4")["id"].as_i64().unwrap();
    assert_eq!(s.json(&format!("/api/media/{scanned}"))["playUrl"], format!("/f/{scanned}"));

    // A rescan sees the download as unchanged and keeps the copy.
    let copy = s.dir.join(format!("data/playback/0/{id}.mp4"));
    let made = fs::metadata(&copy).unwrap().modified().unwrap();
    s.post(&format!("/api/roots/{}/scan", s.root_id()), json!(null));
    s.wait("the rescan", || fs::read_to_string(s.dir.join("server.log")).unwrap().contains("5 files: 0 new, 0 moved, 0 changed"));
    assert_eq!(detail()["playUrl"], format!("/p/{id}"));
    assert_eq!(fs::metadata(&copy).unwrap().modified().unwrap(), made);

    s.send(Method::DELETE, &format!("/api/media/{id}"), json!(null));
    assert!(!copy.exists(), "the copy goes with the file");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn failed_copies_are_retried_and_outdated_ones_dropped() {
    let dir = std::env::temp_dir().join(format!("hoard-playback-retry-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp4");
    hevc(&clip);
    let bin = common::fake_ytdlp(&dir, &clip);
    // ffmpeg, except that conversions fail while the `broken` file exists.
    let broken = dir.join("broken");
    fs::write(&broken, "").unwrap();
    let ffmpeg = common::script(
        &dir.join("ffmpeg"),
        &format!("case \"$*\" in *playback-*) [ -e '{}' ] && exit 1 ;; esac\nexec ffmpeg \"$@\"\n", broken.display()),
    );

    let s = Server::start_with(&[("HOARD_YTDLP_BIN", &bin), ("HOARD_FFMPEG", &ffmpeg)]);
    s.processed(3);
    s.post("/api/import", json!({ "urls": ["https://example.com/dance"] }));
    s.wait("the conversion to fail", || {
        let tasks = s.json("/api/tasks");
        tasks["tasks"].as_array().unwrap().iter().any(|t| t["kind"] == "playback" && t["state"] == "failed")
    });
    let id = s.by_name("dance.mp4")["id"].as_i64().unwrap();
    let play_url = || s.json(&format!("/api/media/{id}"))["playUrl"].as_str().unwrap().to_string();
    let scan = || s.post(&format!("/api/roots/{}/scan", s.root_id()), json!(null));
    assert_eq!(play_url(), format!("/f/{id}"));

    fs::remove_file(&broken).unwrap();
    scan();
    s.wait("the retry", || play_url() == format!("/p/{id}"));

    // Replaced by something that cannot even be probed.
    fs::write(s.lib.join("dance.mp4"), b"not a video").unwrap();
    scan();
    s.wait("the copy to be dropped", || play_url() == format!("/f/{id}"));
    let copy = s.dir.join(format!("data/playback/0/{id}.mp4"));
    s.wait("its file to go", || !copy.exists());
    fs::remove_dir_all(&dir).unwrap();
}
