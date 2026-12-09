use chrono::Local;
use eyre::{bail, ContextCompat, Result};
use rand::distr::Alphanumeric;
use rand::Rng;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use which::which;

pub fn get_local_time() -> String {
    let now = Local::now();
    now.format("%Y-%m-%d %H-%M-%S").to_string()
}

pub fn random_string(length: usize) -> String {
    rand::rng().sample_iter(&Alphanumeric).take(length).map(char::from).collect()
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(not(windows))]
const EXECUTABLE_NAME: &str = "ffmpeg";

#[cfg(windows)]
const EXECUTABLE_NAME: &str = "ffmpeg.exe";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn get_vibe_temp_folder() -> PathBuf {
    use chrono::Local;
    let current_datetime = Local::now();
    let formatted_datetime = current_datetime.format("%Y-%m-%d").to_string();
    let dir = std::env::temp_dir().join(format!("vibe_temp_{}", formatted_datetime));
    if std::fs::create_dir_all(&dir).is_ok() {
        return dir;
    }
    std::env::temp_dir()
}

pub fn find_ffmpeg_path() -> Option<PathBuf> {
    if let Ok(path) = which(EXECUTABLE_NAME) {
        return Some(path);
    }

    let cwd = std::env::current_dir().ok()?;
    let ffmpeg_in_cwd = cwd.join(EXECUTABLE_NAME);
    if ffmpeg_in_cwd.is_file() && ffmpeg_in_cwd.exists() {
        return Some(ffmpeg_in_cwd);
    }

    if let Ok(exe_path) = std::env::current_exe() {
        let exe_folder = exe_path.parent()?;
        let ffmpeg_in_exe_folder = exe_folder.join(EXECUTABLE_NAME);
        if ffmpeg_in_exe_folder.exists() {
            return Some(ffmpeg_in_exe_folder);
        }
        #[cfg(target_os = "macos")]
        {
            let resources_folder = exe_folder.join("../Resources");
            let ffmpeg_in_resources = resources_folder.join(EXECUTABLE_NAME);
            if ffmpeg_in_resources.exists() {
                return Some(ffmpeg_in_resources);
            }
        }
    }

    None
}

pub fn normalize(input: PathBuf, output: PathBuf, additional_ffmpeg_args: Option<Vec<String>>) -> Result<()> {
    let ffmpeg_path = find_ffmpeg_path().context("ffmpeg not found")?;
    tracing::debug!("ffmpeg path is {}", ffmpeg_path.display());

    let mut cmd = Command::new(ffmpeg_path);
    let cmd = cmd.stderr(Stdio::piped()).args([
        "-i",
        input.to_str().context("tostr")?,
        "-ar",
        "16000",
        "-ac",
        "1",
        "-c:a",
        "pcm_s16le",
    ]);

    cmd.args(additional_ffmpeg_args.unwrap_or_default());

    cmd.args([output.to_str().context("tostr")?, "-hide_banner", "-y", "-loglevel", "error"]);

    tracing::debug!("cmd: {:?}", cmd);

    let cmd = cmd.stdin(Stdio::null());

    #[cfg(windows)]
    let cmd = cmd.creation_flags(CREATE_NO_WINDOW);

    let mut pid = cmd.spawn()?;
    if !pid.wait()?.success() {
        let mut stderr_output = String::new();
        if let Some(ref mut stderr) = pid.stderr {
            stderr.take(1000).read_to_string(&mut stderr_output)?;
        }
        bail!("unable to convert file: {:?} args: {:?}", stderr_output, cmd.get_args());
    }

    if !output.exists() {
        bail!("seems like ffmpeg failed for some reason. output not exists")
    }
    Ok(())
}

pub fn merge_wav_files(a: PathBuf, b: PathBuf, dst: PathBuf) -> Result<()> {
    let ffmpeg_path = find_ffmpeg_path().context("ffmpeg not found")?;
    let output = dst.to_str().context("tostr")?;

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-i",
        a.to_str().context("tostr")?,
        "-i",
        b.to_str().context("tostr")?,
        "-filter_complex",
        // amix averages by default, which costs 6 dB on a two-input mix, and `-ac 2` used to
        // add another 3 dB of mono->stereo rematrix on top -- 9 dB thrown away on every
        // recording that had system audio selected. Sum instead, and let normalize() do the
        // single downmix to mono rather than producing stereo here just to collapse it later.
        // Summing can clip when the mic and the meeting are both loud, so cap the peaks.
        "amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.97",
        output,
        "-hide_banner",
        "-y",
        "-loglevel",
        "error",
    ])
    .stdin(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut pid = cmd.spawn()?;
    if !pid.wait()?.success() {
        bail!("unable to merge files");
    }
    Ok(())
}

/// The sound of `input` (a video, as a rule) as an .m4a at `output`. The track is copied as it is when
/// it is AAC, as in Tyto's own recordings and most MP4s, so it is quick and loses nothing; anything else
/// (Opus in a WebM, say) is encoded to AAC.
pub fn extract_audio(ffmpeg: &std::path::Path, input: &std::path::Path, output: &std::path::Path) -> Result<()> {
    let run = |codec: &[&str]| -> Result<String> {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(input)
            .args(["-map", "0:a:0", "-vn", "-sn", "-dn"])
            .args(codec)
            .args(["-movflags", "+faststart", "-f", "ipod"])
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let done = cmd.output()?;
        Ok(if done.status.success() {
            String::new()
        } else {
            String::from_utf8_lossy(&done.stderr).chars().take(1000).collect::<String>() + " "
        })
    };
    let copied = run(&["-c:a", "copy"])?;
    if copied.is_empty() {
        return Ok(());
    }
    let encoded = run(&["-c:a", "aac", "-b:a", "160k"])?;
    if encoded.is_empty() {
        return Ok(());
    }
    let _ = std::fs::remove_file(output);
    bail!("unable to extract the audio: {copied}{encoded}")
}

#[cfg(test)]
mod extract_audio_tests {
    use super::*;

    /// Tyto's own ffmpeg, as `task setup` puts it in `binaries/`; the system one otherwise.
    fn ffmpeg() -> Option<PathBuf> {
        let binaries = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries");
        let own = std::fs::read_dir(binaries)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("ffmpeg-"))
            });
        let found = own.or_else(find_ffmpeg_path);
        // CI has Tyto's ffmpeg, so a missing one there is a broken setup, not a reason to skip.
        assert!(found.is_some() || std::env::var_os("CI").is_none(), "no ffmpeg in CI");
        found
    }

    fn make(ffmpeg: &std::path::Path, args: &[&str], path: &std::path::Path) {
        let status = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(args)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn has_only_audio(ffmpeg: &std::path::Path, path: &std::path::Path) -> bool {
        let probe = Command::new(ffmpeg).args(["-hide_banner", "-i"]).arg(path).output().unwrap();
        let info = String::from_utf8_lossy(&probe.stderr);
        info.contains("Audio: aac") && !info.contains("Video:")
    }

    #[test]
    fn copies_aac_out_of_an_mp4_and_encodes_opus() {
        let Some(ffmpeg) = ffmpeg() else {
            eprintln!("no ffmpeg, skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("call.mp4");
        let lavfi = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=160x120",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
        ];
        make(
            &ffmpeg,
            &[&lavfi[..], &["-c:v", "mpeg4", "-c:a", "aac", "-shortest"]].concat(),
            &mp4,
        );
        let out = dir.path().join("call.m4a");
        extract_audio(&ffmpeg, &mp4, &out).unwrap();
        assert!(has_only_audio(&ffmpeg, &out));

        let mkv = dir.path().join("call.mkv");
        make(
            &ffmpeg,
            &[&lavfi[..], &["-c:v", "mpeg4", "-c:a", "flac", "-shortest"]].concat(),
            &mkv,
        );
        let out = dir.path().join("other.m4a");
        extract_audio(&ffmpeg, &mkv, &out).unwrap();
        assert!(has_only_audio(&ffmpeg, &out));
    }

    #[test]
    fn a_file_without_sound_is_an_error_and_leaves_nothing() {
        let Some(ffmpeg) = ffmpeg() else {
            eprintln!("no ffmpeg, skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("silent.mp4");
        make(
            &ffmpeg,
            &["-f", "lavfi", "-i", "testsrc=duration=1:size=160x120", "-c:v", "mpeg4"],
            &mp4,
        );
        let out = dir.path().join("silent.m4a");
        assert!(extract_audio(&ffmpeg, &mp4, &out).is_err());
        assert!(!out.exists());
    }
}
