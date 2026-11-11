//! The Recorder (Unity's Recorder package): the editor window recorded to a
//! video (`editor.record`, Window > General > Recorder).
//!
//! While recording, the window is captured at a fixed rate (Bevy's
//! `Screenshot` of the editor window, read back from the GPU, so it works
//! while the window is unfocused or covered) and every frame is streamed raw
//! into an `ffmpeg` process that writes an H.264 `.mp4`. The video keeps real
//! time: each frame has a slot (`seconds * fps`); a slot the editor missed
//! (a slow frame) repeats the frame before it.
//!
//! The recorder is one explicit state ([`Recorder`]): Idle, Recording, or
//! Finishing (the writer thread is closing the file). Start and stop are
//! requests; the Finishing → Idle step looks at the writer thread each frame
//! while finishing, because a thread sends the ECS no event.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use bevy::winit::{UpdateMode, WinitSettings};
use serde_json::{Value, json};

use crate::remote::{p, p_str};
use crate::state::EditorState;

/// Frames waiting for the writer; more than this and a frame is dropped (its
/// slot repeats the frame before it).
const QUEUE: usize = 8;

/// What a recording counted (shared with the writer thread).
#[derive(Default)]
pub struct RecordStats {
    /// Frames written to the video.
    pub frames: AtomicU64,
    /// Slots filled with the frame before (the editor was slower than fps).
    pub repeated: AtomicU64,
    /// Captured frames left out (queue full, late, or another size).
    pub dropped: AtomicU64,
    /// The video's size, `w << 32 | h` (0 until the first frame).
    pub size: AtomicU64,
    pub error: Mutex<Option<String>>,
}

impl RecordStats {
    fn fail(&self, e: String) {
        let mut err = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if err.is_none() {
            error!("Recorder: {e}");
            *err = Some(e);
        }
    }

    fn json(&self, fps: f64) -> Value {
        let frames = self.frames.load(Ordering::Relaxed);
        let repeated = self.repeated.load(Ordering::Relaxed);
        let size = self.size.load(Ordering::Relaxed);
        json!({
            "frames": frames,
            "repeated": repeated,
            "dropped": self.dropped.load(Ordering::Relaxed),
            "seconds": (frames + repeated) as f64 / fps,
            "size": if size == 0 { Value::Null } else { json!([size >> 32, size & 0xffff_ffff]) },
            "error": self.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        })
    }
}

/// How a recording was asked for.
#[derive(Clone, Debug)]
pub struct RecordSettings {
    pub path: PathBuf,
    pub fps: f64,
    /// H.264 quality (0-51, lower is better).
    pub crf: u32,
    pub ffmpeg: String,
}

/// One running recording.
pub struct RecordingRun {
    settings: RecordSettings,
    /// `Time<Real>` seconds when it started.
    started: f64,
    /// The next slot to capture.
    next_slot: u64,
    frames: SyncSender<Frame>,
    stats: Arc<RecordStats>,
    writer: JoinHandle<()>,
    /// The window's unfocused update mode before recording (put back on stop).
    unfocused_before: Option<UpdateMode>,
}

/// A finished recording.
pub struct RecordingDone {
    settings: RecordSettings,
    stats: Arc<RecordStats>,
}

/// The recorder's state; transitions in [`start`], [`stop`] and
/// [`recorder_frame`].
#[derive(Resource, Default)]
pub enum Recorder {
    #[default]
    Idle,
    Recording(RecordingRun),
    /// Stopped; the writer is finishing the file.
    Finishing(RecordingDone, JoinHandle<()>),
    /// The last recording (its file is complete).
    Done(RecordingDone),
}

/// A capture in flight: the slot it fills.
#[derive(Component)]
pub struct RecordFrame {
    slot: u64,
    frames: SyncSender<Frame>,
    stats: Arc<RecordStats>,
}

/// A captured frame for the writer thread.
struct Frame {
    slot: u64,
    width: u32,
    height: u32,
    format: TextureFormat,
    data: Vec<u8>,
}

/// Start recording into `settings.path`.
pub fn start(world: &mut World, settings: RecordSettings) -> Result<(), String> {
    match *world.get_resource_or_init::<Recorder>() {
        Recorder::Recording(_) => return Err("already recording: stop it first (editor.record {action: 'stop'})".into()),
        Recorder::Finishing(..) => return Err("the last recording is still being finished: try again in a moment".into()),
        Recorder::Idle | Recorder::Done(_) => {}
    }
    if let Some(dir) = settings.path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let (tx, rx) = sync_channel::<Frame>(QUEUE);
    let stats = Arc::new(RecordStats::default());
    let writer = {
        let (settings, stats) = (settings.clone(), stats.clone());
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || write_video(rx, &settings, &stats))
            .map_err(|e| e.to_string())?
    };
    // The window renders at full speed while recording, focused or not.
    let unfocused_before = world.get_resource_mut::<WinitSettings>().map(|mut s| {
        let before = s.unfocused_mode;
        s.unfocused_mode = UpdateMode::Continuous;
        before
    });
    let started = world.resource::<Time<Real>>().elapsed_secs_f64();
    // (Debug level: a recording of the editor shouldn't show its own file path in the Console.)
    debug!("Recorder: recording {} at {} fps", settings.path.display(), settings.fps);
    *world.resource_mut::<Recorder>() =
        Recorder::Recording(RecordingRun { settings, started, next_slot: 0, frames: tx, stats, writer, unfocused_before });
    Ok(())
}

/// Stop recording; the file is complete when the state is Done.
pub fn stop(world: &mut World) -> Result<(), String> {
    let state = std::mem::take(&mut *world.get_resource_or_init::<Recorder>());
    let Recorder::Recording(run) = state else {
        *world.resource_mut::<Recorder>() = state;
        return Err("not recording".into());
    };
    if let (Some(mode), Some(mut winit)) = (run.unfocused_before, world.get_resource_mut::<WinitSettings>()) {
        winit.unfocused_mode = mode;
    }
    // Dropping the sender (and the in-flight captures' copies, as they land)
    // ends the writer's loop.
    let RecordingRun { settings, frames, stats, writer, .. } = run;
    drop(frames);
    *world.resource_mut::<Recorder>() = Recorder::Finishing(RecordingDone { settings, stats }, writer);
    Ok(())
}

/// Last: request this frame's capture when its slot is due; move a finished
/// recording to Done.
pub fn recorder_frame(
    mut commands: Commands,
    recorder: Option<ResMut<Recorder>>,
    time: Res<Time<Real>>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    finished_captures: Query<Entity, (With<RecordFrame>, Without<Screenshot>)>,
) {
    for e in &finished_captures {
        commands.entity(e).despawn();
    }
    let Some(mut recorder) = recorder else { return };
    match &mut *recorder {
        Recorder::Recording(run) => {
            let due = ((time.elapsed_secs_f64() - run.started) * run.settings.fps).floor().max(0.0) as u64;
            if due < run.next_slot {
                return;
            }
            let Some(window) = editor_window.0.or_else(|| primary.iter().next()) else { return };
            run.next_slot = due + 1;
            commands
                .spawn((
                    Screenshot::window(window),
                    RecordFrame { slot: due, frames: run.frames.clone(), stats: run.stats.clone() },
                ))
                .observe(send_frame);
        }
        Recorder::Finishing(..) => finish_if_written(&mut recorder),
        Recorder::Idle | Recorder::Done(_) => {}
    }
}

/// Finishing → Done once the writer thread has closed the file.
fn finish_if_written(recorder: &mut Recorder) {
    if !matches!(recorder, Recorder::Finishing(_, writer) if writer.is_finished()) {
        return;
    }
    if let Recorder::Finishing(done, writer) = std::mem::take(recorder) {
        let _ = writer.join();
        debug!("Recorder: finished {}", done.settings.path.display());
        *recorder = Recorder::Done(done);
    }
}

/// A capture landed: hand its pixels to the writer.
fn send_frame(ev: On<ScreenshotCaptured>, captures: Query<&RecordFrame>) {
    let Ok(capture) = captures.get(ev.entity) else { return };
    let Some(data) = ev.image.data.clone() else { return };
    let size = ev.image.texture_descriptor.size;
    let frame =
        Frame { slot: capture.slot, width: size.width, height: size.height, format: ev.image.texture_descriptor.format, data };
    match capture.frames.try_send(frame) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            capture.stats.dropped.fetch_add(1, Ordering::Relaxed);
        }
        // The recording stopped meanwhile.
        Err(TrySendError::Disconnected(_)) => {}
    }
}

/// ffmpeg's raw pixel format for a window's texture format.
fn pixel_format(format: TextureFormat) -> Option<&'static str> {
    match format {
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => Some("bgra"),
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => Some("rgba"),
        _ => None,
    }
}

/// The ffmpeg arguments for raw frames of `width` x `height` on stdin.
pub fn ffmpeg_args(settings: &RecordSettings, width: u32, height: u32, pix_fmt: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", pix_fmt]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.extend([
        "-s".into(),
        format!("{width}x{height}"),
        "-r".into(),
        format!("{}", settings.fps),
        "-i".into(),
        "-".into(),
        // H.264 needs even sizes.
        "-vf".into(),
        "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        settings.crf.to_string(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        settings.path.display().to_string(),
    ]);
    args
}

/// The writer thread: frames in slot order into ffmpeg, repeating the last
/// frame for missed slots, until the recording stops.
fn write_video(frames: Receiver<Frame>, settings: &RecordSettings, stats: &RecordStats) {
    let mut ffmpeg: Option<(Child, std::process::ChildStdin)> = None;
    let mut size = (0, 0);
    let mut next_slot = 0u64;
    let mut last: Option<Vec<u8>> = None;
    for frame in frames {
        if ffmpeg.is_none() {
            let Some(pix_fmt) = pixel_format(frame.format) else {
                stats.fail(format!("the window's format {:?} can't be recorded", frame.format));
                return;
            };
            size = (frame.width, frame.height);
            stats.size.store((u64::from(frame.width) << 32) | u64::from(frame.height), Ordering::Relaxed);
            let log = settings.path.with_extension("ffmpeg.log");
            let mut command = Command::new(&settings.ffmpeg);
            command
                .args(ffmpeg_args(settings, frame.width, frame.height, pix_fmt))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(&log).map(Stdio::from).unwrap_or_else(|_| Stdio::null()));
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                // No console window for ffmpeg.
                command.creation_flags(0x0800_0000);
            }
            match command.spawn() {
                Ok(mut child) => {
                    let Some(stdin) = child.stdin.take() else {
                        stats.fail("ffmpeg has no stdin".into());
                        return;
                    };
                    ffmpeg = Some((child, stdin));
                }
                Err(e) => {
                    stats.fail(format!("could not run ffmpeg ('{}'): {e}; install ffmpeg or pass its path", settings.ffmpeg));
                    return;
                }
            }
        }
        let Some((_, stdin)) = ffmpeg.as_mut() else { return };
        let expected = size.0 as usize * size.1 as usize * 4;
        if (frame.width, frame.height) != size || frame.data.len() != expected || frame.slot < next_slot {
            stats.dropped.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        while next_slot < frame.slot {
            if let Some(previous) = &last {
                if let Err(e) = stdin.write_all(previous) {
                    stats.fail(format!("ffmpeg stopped: {e}"));
                    return;
                }
                stats.repeated.fetch_add(1, Ordering::Relaxed);
            }
            next_slot += 1;
        }
        if let Err(e) = stdin.write_all(&frame.data) {
            stats.fail(format!("ffmpeg stopped: {e}"));
            return;
        }
        stats.frames.fetch_add(1, Ordering::Relaxed);
        next_slot += 1;
        last = Some(frame.data);
    }
    if let Some((mut child, stdin)) = ffmpeg {
        drop(stdin);
        match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => stats.fail(format!(
                "ffmpeg exited with {status} (see {})",
                settings.path.with_extension("ffmpeg.log").display()
            )),
            Err(e) => stats.fail(e.to_string()),
        }
    }
}

/// The recorder's state as JSON.
pub fn status_json(world: &mut World) -> Value {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    match &*world.get_resource_or_init::<Recorder>() {
        Recorder::Idle => json!({ "state": "idle" }),
        Recorder::Recording(run) => {
            let mut v = run.stats.json(run.settings.fps);
            v["state"] = json!("recording");
            v["path"] = json!(run.settings.path.display().to_string());
            v["elapsed"] = json!(now - run.started);
            v
        }
        Recorder::Finishing(done, _) => {
            let mut v = done.stats.json(done.settings.fps);
            v["state"] = json!("finishing");
            v["path"] = json!(done.settings.path.display().to_string());
            v
        }
        Recorder::Done(done) => {
            let mut v = done.stats.json(done.settings.fps);
            v["state"] = json!("idle");
            v["path"] = json!(done.settings.path.display().to_string());
            v["exists"] = json!(done.settings.path.is_file());
            v
        }
    }
}

/// Whether a recording is running (the Window menu's label).
pub fn is_recording(world: &World) -> bool {
    matches!(world.get_resource::<Recorder>(), Some(Recorder::Recording(_)))
}

/// The project folder (relative recording paths start there).
fn project_base(world: &World) -> PathBuf {
    world.resource::<EditorState>().mode.project_dir().cloned().unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// Default settings: `<project>/recordings/rec-<unix time>.mp4`, 30 fps.
pub fn default_settings(world: &World) -> RecordSettings {
    let base = project_base(world);
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    RecordSettings { path: base.join("recordings").join(format!("rec-{n}.mp4")), fps: 30.0, crf: 18, ffmpeg: "ffmpeg".into() }
}

/// `editor.record {action, path, fps, crf, ffmpeg, window_size, ui_scale}`.
pub fn m_record(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let size = p(&params, "window_size").map(crate::remote::json_vec2).transpose()?;
    if size.is_some_and(|size| size.x < 320.0 || size.y < 240.0) {
        return Err("window_size must be at least [320, 240]".into());
    }
    let ui_scale = p(&params, "ui_scale").map(ui_scale_param).transpose()?;
    if size.is_some() || ui_scale.is_some() {
        let window = world
            .resource::<crate::EditorWindow>()
            .0
            .or_else(|| world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next())
            .ok_or("no window")?;
        if let Some(mut w) = world.get_mut::<Window>(window) {
            // The scale first: the physical size then stays what was asked for.
            if let Some(scale) = ui_scale {
                w.resolution.set_scale_factor_override(scale);
            }
            if let Some(size) = size {
                w.resolution.set_physical_resolution(size.x as u32, size.y as u32);
            }
        }
    }
    match p_str(&params, "action").as_deref().unwrap_or("status") {
        "start" => {
            let mut settings = default_settings(world);
            if let Some(path) = p_str(&params, "path") {
                let path = PathBuf::from(path);
                settings.path = if path.is_absolute() { path } else { project_base(world).join(path) };
                if settings.path.extension().is_none() {
                    settings.path.set_extension("mp4");
                }
            }
            if let Some(fps) = p(&params, "fps").and_then(Value::as_f64) {
                if !(1.0..=60.0).contains(&fps) {
                    return Err("fps must be 1 to 60".into());
                }
                settings.fps = fps;
            }
            if let Some(crf) = p(&params, "crf").and_then(Value::as_u64) {
                settings.crf = crf.min(51) as u32;
            }
            if let Some(ffmpeg) = p_str(&params, "ffmpeg") {
                settings.ffmpeg = ffmpeg;
            }
            start(world, settings)?;
        }
        "stop" => stop(world)?,
        "status" => {}
        other => return Err(format!("unknown action '{other}' (start, stop or status)")),
    }
    Ok(status_json(world))
}

/// `ui_scale`: how many pixels one UI point takes (2 in a 3840x2160 window
/// gives the layout of 1920x1080 with twice the detail, for zoom-ins in a
/// video), or `"system"` for the display's own scale again. `Some(n)` is the
/// window's scale factor override, `None` removes it.
fn ui_scale_param(value: &Value) -> Result<Option<f32>, String> {
    if value.as_str() == Some("system") {
        return Ok(None);
    }
    match value.as_f64() {
        Some(scale) if (0.5..=4.0).contains(&scale) => Ok(Some(scale as f32)),
        _ => Err("ui_scale must be a number from 0.5 to 4, or \"system\"".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_scale_is_a_number_in_range_or_system() {
        assert_eq!(ui_scale_param(&json!(2)), Ok(Some(2.0)));
        assert_eq!(ui_scale_param(&json!(1.5)), Ok(Some(1.5)));
        assert_eq!(ui_scale_param(&json!("system")), Ok(None));
        assert!(ui_scale_param(&json!(0)).is_err());
        assert!(ui_scale_param(&json!(8)).is_err());
        assert!(ui_scale_param(&json!("big")).is_err());
    }

    #[test]
    fn ffmpeg_gets_raw_frames_of_the_window_size() {
        let s = RecordSettings { path: PathBuf::from("out.mp4"), fps: 30.0, crf: 18, ffmpeg: "ffmpeg".into() };
        let args = ffmpeg_args(&s, 1920, 1080, "bgra");
        let joined = args.join(" ");
        assert!(joined.contains("-f rawvideo -pix_fmt bgra -s 1920x1080 -r 30 -i -"), "{joined}");
        assert!(joined.ends_with("out.mp4"));
        assert_eq!(pixel_format(TextureFormat::Bgra8UnormSrgb), Some("bgra"));
        assert_eq!(pixel_format(TextureFormat::Rgba16Float), None);
    }

    /// Missed slots repeat the frame before; late frames are dropped. (No
    /// ffmpeg here: a program that doesn't exist makes the writer stop at
    /// the first frame with an error.)
    #[test]
    fn a_missing_ffmpeg_is_an_error_not_a_hang() {
        let (tx, rx) = sync_channel::<Frame>(4);
        let stats = RecordStats::default();
        let s = RecordSettings {
            path: std::env::temp_dir().join("bevy_editor_recorder_test.mp4"),
            fps: 30.0,
            crf: 18,
            ffmpeg: "no-such-ffmpeg-program".into(),
        };
        tx.send(Frame { slot: 0, width: 2, height: 2, format: TextureFormat::Bgra8UnormSrgb, data: vec![0; 16] }).unwrap();
        drop(tx);
        write_video(rx, &s, &stats);
        assert!(stats.error.lock().unwrap().as_deref().is_some_and(|e| e.contains("ffmpeg")));
        assert_eq!(stats.frames.load(Ordering::Relaxed), 0);
    }
}
