//! Bounded-duration cross-platform screen recording argument builder.

use std::path::Path;

#[derive(Debug, Clone)]
pub struct ScreenRecordOptions {
    pub fps: u32,
    pub duration_secs: u32,
    /// Optional capture region `(x, y, width, height)`.
    pub region: Option<(u32, u32, u32, u32)>,
    pub include_audio: bool,
    pub audio_device: Option<String>,
}

impl Default for ScreenRecordOptions {
    fn default() -> Self {
        Self {
            fps: 30,
            duration_secs: 10,
            region: None,
            include_audio: false,
            audio_device: None,
        }
    }
}

/// Build FFmpeg args for bounded-duration screen recording on the current OS.
pub fn build_screen_record_args(output: &Path, opts: &ScreenRecordOptions) -> Vec<String> {
    build_screen_record_args_for_os(output, opts, std::env::consts::OS)
}

pub(crate) fn build_screen_record_args_for_os(
    output: &Path,
    opts: &ScreenRecordOptions,
    os: &str,
) -> Vec<String> {
    let fps = opts.fps.clamp(1, 120);
    let dur = opts.duration_secs.max(1);
    let mut args = vec!["-y".to_string(), "-hide_banner".to_string()];

    match os {
        "windows" => {
            args.extend([
                "-f".to_string(),
                "gdigrab".to_string(),
                "-framerate".to_string(),
                fps.to_string(),
            ]);
            if let Some((x, y, w, h)) = opts.region {
                args.extend([
                    "-offset_x".to_string(),
                    x.to_string(),
                    "-offset_y".to_string(),
                    y.to_string(),
                    "-video_size".to_string(),
                    format!("{w}x{h}"),
                ]);
            }
            args.extend(["-i".to_string(), "desktop".to_string()]);
            if opts.include_audio {
                let dev = opts
                    .audio_device
                    .as_deref()
                    .unwrap_or("virtual-audio-capturer");
                args.extend([
                    "-f".to_string(),
                    "dshow".to_string(),
                    "-i".to_string(),
                    format!("audio={dev}"),
                ]);
            }
        }
        "macos" => {
            args.extend([
                "-f".to_string(),
                "avfoundation".to_string(),
                "-framerate".to_string(),
                fps.to_string(),
                "-i".to_string(),
            ]);
            if opts.include_audio {
                let dev = opts.audio_device.as_deref().unwrap_or("0");
                args.push(format!("1:{dev}"));
            } else {
                args.push("1:none".to_string());
            }
        }
        _ => {
            // Linux / BSD X11 fallback.
            args.extend([
                "-f".to_string(),
                "x11grab".to_string(),
                "-framerate".to_string(),
                fps.to_string(),
            ]);
            let input = if let Some((x, y, w, h)) = opts.region {
                args.extend(["-video_size".to_string(), format!("{w}x{h}")]);
                format!(":0.0+{x},{y}")
            } else {
                ":0.0".to_string()
            };
            args.extend(["-i".to_string(), input]);
            if opts.include_audio {
                let dev = opts.audio_device.as_deref().unwrap_or("default");
                args.extend([
                    "-f".to_string(),
                    "pulse".to_string(),
                    "-i".to_string(),
                    dev.to_string(),
                ]);
            }
        }
    }

    args.extend([
        "-t".to_string(),
        dur.to_string(),
        "-c:v".to_string(),
        "libx264".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_record_args_use_platform_backend_and_bound_duration() {
        let opts = ScreenRecordOptions {
            fps: 30,
            duration_secs: 15,
            region: Some((10, 20, 640, 480)),
            include_audio: true,
            audio_device: Some("Mic".into()),
        };

        let win = build_screen_record_args_for_os(Path::new("out.mp4"), &opts, "windows");
        assert!(win.windows(2).any(|w| w == ["-f", "gdigrab"]));
        assert!(win.windows(2).any(|w| w == ["-video_size", "640x480"]));
        assert!(win.windows(2).any(|w| w == ["-t", "15"]));
        assert!(win.windows(2).any(|w| w == ["-f", "dshow"]));

        let linux = build_screen_record_args_for_os(Path::new("out.mp4"), &opts, "linux");
        assert!(linux.windows(2).any(|w| w == ["-f", "x11grab"]));
        assert!(linux.windows(2).any(|w| w == ["-i", ":0.0+10,20"]));
        assert!(linux.windows(2).any(|w| w == ["-t", "15"]));

        let mac = build_screen_record_args_for_os(Path::new("out.mp4"), &opts, "macos");
        assert!(mac.windows(2).any(|w| w == ["-f", "avfoundation"]));
        assert!(mac.windows(2).any(|w| w == ["-i", "1:Mic"]));
        assert!(mac.windows(2).any(|w| w == ["-t", "15"]));
    }
}
