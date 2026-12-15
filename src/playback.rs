//! Playback copies: downloads that arrive as HEVC, which many browsers play
//! as sound without a picture, get an H.264 copy in the data directory. The
//! player loads the copy; the original stays in the library untouched.
//!
//! Only downloads are converted. A scanned library may hold terabytes of HEVC
//! films, and copying those is not something to start unasked.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension};
use tokio::process::Command;

use crate::{
    config::Config,
    db::params,
    events::{Event, Task},
    media,
    state::App,
};

pub fn path(cfg: &Config, id: i64) -> PathBuf {
    cfg.playback_dir().join((id / 1000).to_string()).join(format!("{id}.mp4"))
}

/// What the player loads, given the row's `playback` state.
pub fn url(id: i64, state: i64) -> String {
    if state == 2 { format!("/p/{id}") } else { format!("/f/{id}") }
}

/// Marks a freshly probed file as needing a copy, or not.
pub fn request(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE media SET playback = (video_codec = 'hevc' AND source_url != '') WHERE id = ?",
        [id],
    )?;
    Ok(())
}

struct Next {
    id: i64,
    title: String,
    size: i64,
    mtime: i64,
    audio_codec: String,
    waiting: u64,
}

fn next(conn: &Connection) -> Result<Option<Next>> {
    Ok(conn
        .query_row(
            "SELECT id, title, size, file_mtime, audio_codec, (SELECT count(*) FROM media WHERE playback = 1)
             FROM media WHERE playback = 1 AND processed = 1 ORDER BY added_at DESC, id DESC LIMIT 1",
            [],
            |r| {
                Ok(Next {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                    audio_codec: r.get(4)?,
                    waiting: r.get::<_, i64>(5)? as u64,
                })
            },
        )
        .optional()?)
}

/// Converts whatever is waiting, newest first and one at a time, then sleeps
/// until woken. The state lives in the table, so a restart carries on.
pub async fn worker(app: App) {
    let mut task: Option<(Task, u64, u64)> = None;
    loop {
        let Some(job) = app.db.run(|c| next(c)).await.unwrap_or(None) else {
            if let Some((t, done, failed)) = task.take() {
                let detail = match failed {
                    0 => format!("{done} converted"),
                    n => format!("{} converted, {n} failed", done - n),
                };
                if failed > 0 && failed == done { t.fail(detail) } else { t.finish(detail) }
            }
            app.playback_wake.notified().await;
            continue;
        };
        let (t, done, failed) = task.get_or_insert_with(|| (app.tasks.start("playback", "Converting videos for playback", 0), 0, 0));
        t.progress(*done, *done + job.waiting, job.title.clone());

        let id = job.id;
        if let Err(e) = convert(&app, &job).await {
            tracing::warn!("playback copy of {id}: {e:#}");
            *failed += 1;
            let marked = app
                .db
                .run(move |c| {
                    Ok(c.execute(
                        "UPDATE media SET playback = 3 WHERE id = ? AND size = ? AND file_mtime = ?",
                        params![id, job.size, job.mtime],
                    )?)
                })
                .await;
            if marked.is_err() {
                // Still marked as waiting; do not spin on it.
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        }
        *done += 1;
    }
}

async fn convert(app: &App, job: &Next) -> Result<()> {
    let id = job.id;
    // Gone since it was picked: nothing to convert, and nothing failed.
    let Some(file) = app.db.run(move |c| media::file(c, id)).await? else { return Ok(()) };
    let tmp = app.cfg.tmp_dir().join(format!("playback-{id}.mp4"));
    let result = encode(&app.cfg.ffmpeg, &file.path(), &job.audio_codec, &tmp).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }

    let out = path(&app.cfg, id);
    if let Some(dir) = out.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::rename(&tmp, &out).await?;
    let (size, mtime) = (job.size, job.mtime);
    let (ready, thumb_ver) = app
        .db
        .run(move |c| {
            // Only for the file that was read: one that changed meanwhile is
            // still waiting and gets converted again.
            let ready = c.execute(
                "UPDATE media SET playback = 2 WHERE id = ? AND playback = 1 AND size = ? AND file_mtime = ?",
                params![id, size, mtime],
            )? > 0;
            let ver: Option<i64> =
                c.query_row("SELECT thumb_ver FROM media WHERE id = ?", [id], |r| r.get(0)).optional()?;
            Ok((ready, ver))
        })
        .await?;
    if !ready {
        let _ = tokio::fs::remove_file(&out).await;
        return Ok(());
    }
    app.events.send(Event::Media { id, thumb_url: media::thumb_url(id, thumb_ver.unwrap_or(0)) });
    Ok(())
}

async fn encode(ffmpeg: &str, input: &Path, audio_codec: &str, out: &Path) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(input)
        // V rather than v: cover art is a video stream too.
        .args(["-map", "0:V:0", "-map", "0:a:0?"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"])
        .args(["-c:a", if audio_codec == "aac" { "copy" } else { "aac" }])
        .args(["-movflags", "+faststart"])
        .arg(out);
    let output = cmd
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .with_context(|| format!("running {ffmpeg}"))?;
    if !output.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}
