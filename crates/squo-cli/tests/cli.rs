use image::codecs::jpeg::JpegEncoder;
use image::{Rgb, RgbImage};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn squo() -> Command {
    Command::new(env!("CARGO_BIN_EXE_squo"))
}

fn scratch_jobs(scratch: &Path) -> PathBuf {
    #[cfg(unix)]
    let name = format!("squo-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    let name = "squo";
    scratch.join(name).join("jobs")
}

#[test]
fn help_and_version_are_terminal_only_commands() {
    let help = squo().arg("--help").output().expect("run help");
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));

    let version = squo().arg("--version").output().expect("run version");
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("squo "));
    let no_input = squo().output().unwrap();
    assert!(no_input.status.success());
    assert!(String::from_utf8_lossy(&no_input.stdout).contains("Usage:"));
}

#[test]
fn invalid_usage_exits_with_code_two() {
    let output = squo()
        .args(["--preset", "unknown"])
        .output()
        .expect("run invalid command");

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid preset"));
}

#[test]
fn timed_out_jobs_retain_structured_errors_and_release_their_workspace() {
    let temp = TestDir::new();
    let input = temp.path.join("photo.jpg");
    write_jpeg(&input, 7);
    let original = fs::read(&input).unwrap();
    let scratch = temp.path.join("temp");
    fs::create_dir(&scratch).unwrap();
    let output = squo()
        .args(["--timeout-ms", "1", "--json"])
        .env("TMP", &scratch)
        .env("TEMP", &scratch)
        .env("TMPDIR", &scratch)
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let record: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(record["error"]["code"], "timed_out");
    assert_eq!(record["error"]["context"]["timeoutMs"], 1);
    assert!(!temp.path.join("photo.squo.jpg").exists());
    assert_eq!(fs::read(input).unwrap(), original);
    assert!(fs::read_dir(scratch_jobs(&scratch)).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("job-")
    }));
}

#[cfg(unix)]
#[test]
fn unix_signals_cancel_the_worker_tree_and_release_its_workspace() {
    use std::ffi::CString;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    struct RunningCli {
        child: std::process::Child,
        worker_pid: PathBuf,
        stopped: bool,
    }
    impl Drop for RunningCli {
        fn drop(&mut self) {
            if !self.stopped {
                if let Ok(pid) = fs::read_to_string(&self.worker_pid) {
                    if let Ok(pid) = pid.trim().parse::<libc::pid_t>() {
                        if pid > 1 {
                            unsafe { libc::kill(-pid, libc::SIGKILL) };
                        }
                    }
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    for signal in [libc::SIGINT, libc::SIGTERM] {
        let temp = TestDir::new();
        let input = temp.path.join("input.jpg");
        write_jpeg(&input, 7);
        let scratch = temp.path.join("temp");
        fs::create_dir(&scratch).unwrap();
        let fifo = temp.path.join("descendant-lease");
        let fifo_name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        let descriptor =
            unsafe { libc::open(fifo_name.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
        assert!(descriptor >= 0);
        let mut descendant_lease = unsafe { fs::File::from_raw_fd(descriptor) };
        let ready = temp.path.join("ready");
        let worker_pid = temp.path.join("worker.pid");
        let worker = temp.path.join("worker.sh");
        fs::write(
            &worker,
            r#"#!/bin/sh
cat >/dev/null
printf '%s\n' "$$" >"$SQUO_TEST_WORKER_PID"
exec 9>"$SQUO_TEST_FIFO"
sleep 10 &
printf ready >"$SQUO_TEST_READY"
wait
"#,
        )
        .unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
        let mut cli = RunningCli {
            child: squo()
                .arg("--worker")
                .arg(worker)
                .arg(&input)
                .env("TMPDIR", &scratch)
                .env("SQUO_TEST_FIFO", &fifo)
                .env("SQUO_TEST_READY", &ready)
                .env("SQUO_TEST_WORKER_PID", &worker_pid)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
            worker_pid,
            stopped: false,
        };
        let started = Instant::now();
        while !ready.exists() {
            assert!(
                cli.child.try_wait().unwrap().is_none(),
                "CLI exited before its worker started"
            );
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "worker did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut byte = [0];
        assert_eq!(
            descendant_lease.read(&mut byte).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "the worker and its descendant must hold the FIFO writer"
        );
        assert_eq!(
            unsafe { libc::kill(cli.child.id() as libc::pid_t, signal) },
            0
        );
        let cancelled = Instant::now();
        let status = loop {
            if let Some(status) = cli.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                cancelled.elapsed() < Duration::from_secs(3),
                "cancellation did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(130));
        // EOF proves all inherited writer handles closed; unlike kill(pid, 0),
        // this does not mistake an exited, unreaped descendant for live work.
        assert_eq!(descendant_lease.read(&mut byte).unwrap(), 0);
        cli.stopped = true;
        assert!(fs::read_dir(scratch_jobs(&scratch)).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("job-")
        }));
        assert!(!temp.path.join("input.squo.jpg").exists());
    }
}

#[test]
fn processes_multiple_files_without_overwriting_inputs() {
    let temp = TestDir::new();
    let first = temp.path.join("first.jpg");
    let second = temp.path.join("second.jpeg");
    write_jpeg(&first, 1);
    write_jpeg(&second, 2);
    let first_original = fs::read(&first).expect("read first");
    let second_original = fs::read(&second).expect("read second");
    let existing_output = temp.path.join("first.squo.jpg");
    fs::write(&existing_output, b"existing output").expect("occupy output name");

    let output = squo()
        .args(["--jobs", "2"])
        .args([first.as_os_str(), second.as_os_str()])
        .output()
        .expect("run cli");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&first).expect("read first"), first_original);
    assert_eq!(fs::read(&second).expect("read second"), second_original);
    assert_eq!(fs::read(existing_output).unwrap(), b"existing output");
    assert!(temp.path.join("first.squo-2.jpg").exists());
    assert!(temp.path.join("second.squo.jpeg").exists());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 2);
}

#[test]
fn folder_input_defaults_to_immediate_files_and_recursion_is_opt_in() {
    let temp = TestDir::new();
    let nested = temp.path.join("nested");
    fs::create_dir(&nested).unwrap();
    write_jpeg(&temp.path.join("top.jpg"), 1);
    write_jpeg(&nested.join("child.jpg"), 2);
    fs::write(temp.path.join("notes.txt"), b"ignored").unwrap();
    let top = squo()
        .args(["--preset", "lossless"])
        .arg(&temp.path)
        .output()
        .unwrap();
    assert!(
        top.status.success(),
        "{}",
        String::from_utf8_lossy(&top.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&top.stdout).lines().count(), 1);
    let all = squo()
        .args(["--preset", "lossless", "--recursive", "--jobs", "2"])
        .arg(&temp.path)
        .arg(temp.path.join("top.jpg"))
        .output()
        .unwrap();
    assert!(
        all.status.success(),
        "{}",
        String::from_utf8_lossy(&all.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&all.stdout).lines().count(), 2);
}

#[test]
fn per_file_failure_does_not_stop_remaining_work() {
    let temp = TestDir::new();
    let bad = temp.path.join("bad.jpg");
    let good = temp.path.join("good.jpg");
    fs::write(&bad, b"not an image").unwrap();
    write_jpeg(&good, 3);
    let output = squo()
        .args([bad.as_os_str(), good.as_os_str()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid_input"));
    assert!(temp.path.join("good.squo.jpg").exists());
    assert!(!temp.path.join("bad.squo.jpg").exists());
}

#[test]
fn missing_worker_is_reported_without_publishing() {
    let temp = TestDir::new();
    let input = temp.path.join("input.jpg");
    write_jpeg(&input, 4);
    let output = squo()
        .arg("--worker")
        .arg(temp.path.join("missing-worker.exe"))
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Could not start worker"));
    assert!(!temp.path.join("input.squo.jpg").exists());
}

#[test]
fn a_closed_result_pipe_stops_cleanly_and_releases_all_admitted_workspaces() {
    use std::process::Stdio;
    let temp = TestDir::new();
    let inputs = temp.path.join("inputs");
    let scratch = temp.path.join("scratch");
    fs::create_dir(&inputs).unwrap();
    fs::create_dir(&scratch).unwrap();
    let bytes = include_bytes!("../../../fixtures/test.png");
    for index in 0..8 {
        fs::write(inputs.join(format!("image-{index}.png")), bytes).unwrap();
    }
    let mut child = squo()
        .args([
            "--json",
            "--jobs",
            "2",
            "--keep-larger",
            "--preset",
            "lossless",
        ])
        .arg(&inputs)
        .env("TMP", &scratch)
        .env("TEMP", &scratch)
        .env("TMPDIR", &scratch)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["error"]["code"], "io");
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Could not write command output"));
    assert!(fs::read_dir(scratch_jobs(&scratch))
        .unwrap()
        .all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("job-")));
    for index in 0..8 {
        assert_eq!(
            fs::read(inputs.join(format!("image-{index}.png"))).unwrap(),
            bytes
        );
    }
    assert_eq!(
        fs::read_dir(&inputs).unwrap().count(),
        9,
        "only the result whose write failed may have been published"
    );
}

#[test]
fn batch_admission_bounds_workspaces_until_results_are_published_and_cleaned() {
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    struct RunningCli(Option<Child>);
    impl Drop for RunningCli {
        fn drop(&mut self) {
            if let Some(child) = &mut self.0 {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let fixture = TestDir::new();
    let worker = fixture
        .path
        .join(format!("admission-worker{}", std::env::consts::EXE_SUFFIX));
    let compiled = Command::new("rustc")
        .args(["--edition=2021", "--crate-name", "admission_worker"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/admission_worker.rs"))
        .arg("-o")
        .arg(&worker)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let real_worker = Path::new(env!("CARGO_BIN_EXE_squo"))
        .with_file_name(format!("squo-worker{}", std::env::consts::EXE_SUFFIX));
    for jobs in [1, 2] {
        let temp = TestDir::new();
        let inputs = temp.path.join("inputs");
        let scratch = temp.path.join("scratch");
        let ready = temp.path.join("ready");
        let release = temp.path.join("release");
        for directory in [&inputs, &scratch, &ready] {
            fs::create_dir(directory).unwrap();
        }
        let bytes = include_bytes!("../../../fixtures/test.png");
        for index in 0..12 {
            fs::write(inputs.join(format!("image-{index:02}.png")), bytes).unwrap();
        }
        let mut cli = RunningCli(Some(
            squo()
                .args(["--preset", "lossless", "--keep-larger", "--json", "--jobs"])
                .arg(jobs.to_string())
                .arg("--worker")
                .arg(&worker)
                .arg(&inputs)
                .env("TMP", &scratch)
                .env("TEMP", &scratch)
                .env("TMPDIR", &scratch)
                .env("SQUO_TEST_READY", &ready)
                .env("SQUO_TEST_RELEASE", &release)
                .env("SQUO_TEST_REAL_WORKER", &real_worker)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ));
        let started = Instant::now();
        while fs::read_dir(&ready).unwrap().count() < jobs {
            assert!(
                cli.0.as_mut().unwrap().try_wait().unwrap().is_none(),
                "CLI exited before workers became ready"
            );
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "workers did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let workspace_count = || {
            fs::read_dir(scratch_jobs(&scratch))
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("job-")
                })
                .count()
        };
        let blocked = Instant::now();
        while blocked.elapsed() < Duration::from_millis(200) {
            assert_eq!(
                workspace_count(),
                jobs,
                "intake must stop at the admission limit"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fs::read_dir(&inputs).unwrap().count(), 12);
        fs::write(&release, b"go").unwrap();
        let released = Instant::now();
        while cli.0.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(
                workspace_count() <= jobs,
                "completed stages must release admission slots"
            );
            assert!(
                released.elapsed() < Duration::from_secs(15),
                "batch did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = cli.0.take().unwrap().wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 12);
        assert_eq!(workspace_count(), 0);
        for index in 0..12 {
            assert_eq!(
                fs::read(inputs.join(format!("image-{index:02}.png"))).unwrap(),
                bytes
            );
            let output = fs::read(inputs.join(format!("image-{index:02}.squo.png"))).unwrap();
            squo_core::validate_output_bytes(&output, squo_core::ImageKind::Png).unwrap();
        }
    }
}

fn write_jpeg(path: &Path, offset: u32) {
    let image = RgbImage::from_fn(128, 128, |x, y| {
        Rgb([
            ((x + offset) % 256) as u8,
            ((y * 2 + offset) % 256) as u8,
            ((x + y + offset) % 256) as u8,
        ])
    });
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 100)
        .encode_image(&image)
        .expect("encode jpeg");
    fs::write(path, bytes).expect("write jpeg");
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("squo-cli-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).expect("create test directory");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn toml_configuration_and_explicit_options_use_the_shared_core_contract() {
    let temp = TestDir::new();
    let input = temp.path.join("source.blob");
    let config = temp.path.join("custom.toml");
    let bytes = include_bytes!("../../../fixtures/test.png");
    fs::write(&input, bytes).unwrap();
    let source = r#"outputFormat = "jpeg"
[configuration]
schemaVersion = 1
engineId = "image-jpeg"
engineSchemaVersion = 1
metadataPolicy = "removeAncillary"
[configuration.options]
quality = 10
"#;
    fs::write(&config, source).unwrap();
    let output = squo()
        .arg("--config")
        .arg(&config)
        .args(["--option", "quality=92", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let record: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(record["event"], "completed");
    assert_eq!(record["outputFormat"], "jpeg");
    let mut request = squo_core::ProcessingRequest::from_toml(source).unwrap();
    request
        .configuration
        .options
        .insert("quality".into(), 92.into());
    let expected = squo_core::process(bytes, &request).unwrap();
    assert_eq!(
        fs::read(temp.path.join("source.squo.jpg")).unwrap(),
        expected.output_bytes
    );
    assert_eq!(fs::read(input).unwrap(), bytes);
}

#[test]
fn invalid_configuration_is_rejected_before_attempting_to_start_a_worker() {
    let temp = TestDir::new();
    let input = temp.path.join("input.png");
    fs::write(&input, include_bytes!("../../../fixtures/test.png")).unwrap();
    let output = squo()
        .args(["--json", "--option", "unknown=4", "--worker"])
        .arg(temp.path.join("missing.exe"))
        .arg(input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let record: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(record["error"]["code"], "unknown_option");
    assert_eq!(record["error"]["context"]["engineId"], "oxipng");
    assert_eq!(record["error"]["context"]["option"], "unknown");
    assert!(output.stdout.is_empty());
}

#[test]
fn native_error_reaches_cli_json_with_code_message_and_context_unchanged() {
    let temp = TestDir::new();
    let input = temp.path.join("broken.png");
    let config = temp.path.join("request.toml");
    let bytes = b"\x89PNG\r\n\x1a\ncorrupt";
    fs::write(&input, bytes).unwrap();
    let request = squo_core::ProcessingRequest {
        output_format: None,
        configuration: Default::default(),
    };
    fs::write(&config, request.to_toml().unwrap()).unwrap();
    let expected = squo_core::process(bytes, &request).unwrap_err();
    let output = squo()
        .args(["--json", "--config"])
        .arg(config)
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let record: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let actual: squo_core::ProcessingError =
        serde_json::from_value(record["error"].clone()).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(fs::read(input).unwrap(), bytes);
    assert!(!temp.path.join("broken.squo.png").exists());
}

#[test]
fn conversion_keeps_larger_candidates_and_same_format_acceptance_is_cli_policy() {
    let temp = TestDir::new();
    let input = temp.path.join("input.png");
    let bytes = include_bytes!("../../../fixtures/test.png");
    fs::write(&input, bytes).unwrap();
    let output = squo()
        .args(["--output-format", "bmp"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bmp = temp.path.join("input.squo.bmp");
    let original = fs::read(&bmp).unwrap();
    assert!(original.len() > bytes.len());
    let kept = squo()
        .args(["--preset", "lossless", "--json"])
        .arg(&bmp)
        .output()
        .unwrap();
    assert!(kept.status.success());
    let record: serde_json::Value = serde_json::from_slice(&kept.stdout).unwrap();
    assert!(record["outputPath"].is_null());
    let copied = squo()
        .args(["--preset", "lossless", "--keep-larger", "--json"])
        .arg(&bmp)
        .output()
        .unwrap();
    assert!(copied.status.success());
    let record: serde_json::Value = serde_json::from_slice(&copied.stdout).unwrap();
    assert_eq!(
        fs::read(record["outputPath"].as_str().unwrap()).unwrap(),
        original
    );
}

#[test]
fn content_detection_controls_output_extension_for_misnamed_inputs() {
    let temp = TestDir::new();
    let input = temp.path.join("really-png.jpg");
    fs::write(&input, include_bytes!("../../../fixtures/test.png")).unwrap();
    let output = squo()
        .args(["--keep-larger", "--preset", "lossless"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(temp.path.join("really-png.squo.png").exists());
    assert!(!temp.path.join("really-png.squo.jpg").exists());
}

#[test]
fn bundled_recipes_preserve_animation_but_full_configurations_remain_explicit() {
    use image::codecs::gif::{GifDecoder, GifEncoder};
    use image::{AnimationDecoder, Frame, Rgba, RgbaImage};
    use std::io::Cursor;

    let temp = TestDir::new();
    let input = temp.path.join("animated.gif");
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder
            .encode_frames(
                [0, 255]
                    .map(|red| Frame::new(RgbaImage::from_pixel(16, 16, Rgba([red, 0, 0, 255])))),
            )
            .unwrap();
    }
    fs::write(&input, &bytes).unwrap();
    for preset in ["balanced", "smallest"] {
        let output = squo()
            .args(["--preset", preset, "--json"])
            .arg(&input)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let record: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(record["outputPath"].is_null());
        assert_eq!(record["outputBytes"], bytes.len());
    }
    let copy = squo()
        .args(["--keep-larger", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(copy.status.success(), "{copy:?}");
    let record: serde_json::Value = serde_json::from_slice(&copy.stdout).unwrap();
    assert_eq!(
        fs::read(record["outputPath"].as_str().unwrap()).unwrap(),
        bytes
    );

    let config = temp.path.join("explicit.toml");
    fs::write(
        &config,
        r#"[configuration]
schemaVersion = 1
engineId = "image-gif"
engineSchemaVersion = 1
"#,
    )
    .unwrap();
    let output = squo()
        .args(["--keep-larger", "--json", "--config"])
        .arg(config)
        .arg(&input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let record: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let encoded = fs::read(record["outputPath"].as_str().unwrap()).unwrap();
    let frames = GifDecoder::new(Cursor::new(encoded))
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(fs::read(input).unwrap(), bytes);
}

#[test]
fn bundled_webp_recipes_preserve_embedded_metadata() {
    use image::codecs::webp::WebPEncoder;
    use image::{DynamicImage, ImageEncoder};

    let temp = TestDir::new();
    let input = temp.path.join("profile.webp");
    let mut bytes = Vec::new();
    let mut encoder = WebPEncoder::new_lossless(&mut bytes);
    encoder.set_icc_profile(b"test profile".to_vec()).unwrap();
    DynamicImage::new_rgb8(16, 16)
        .write_with_encoder(encoder)
        .unwrap();
    fs::write(&input, &bytes).unwrap();
    let output = squo()
        .args(["--preset", "smallest", "--keep-larger", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let record: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        fs::read(record["outputPath"].as_str().unwrap()).unwrap(),
        bytes
    );
}
