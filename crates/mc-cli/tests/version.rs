use std::process::Command;

#[test]
fn version_flags_report_current_version() {
    let expected = format!("media-conv {}", mc_update::current_version());

    for flag in ["version", "--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_media-conv"))
            .arg(flag)
            .output()
            .expect("failed to execute media-conv binary");
        assert!(
            output.status.success(),
            "media-conv {flag} exited with {}",
            output.status
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim(), expected, "unexpected output for {flag}");
    }
}

#[test]
fn help_banner_reports_current_version() {
    let expected_prefix = format!("media-conv {} ", mc_update::current_version());
    let output = Command::new(env!("CARGO_BIN_EXE_media-conv"))
        .arg("--help")
        .output()
        .expect("failed to execute media-conv --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("");
    assert!(
        first_line.starts_with(&expected_prefix),
        "expected help banner to start with {expected_prefix:?}, got {first_line:?}"
    );
}
