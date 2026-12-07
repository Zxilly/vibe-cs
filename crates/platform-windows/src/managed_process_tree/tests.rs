use super::*;

#[cfg(windows)]
use std::{collections::BTreeSet, ffi::OsStr, path::PathBuf};

#[cfg(windows)]
use super::spec::{build_environment_block, quote_windows_argument};
#[cfg(windows)]
use super::win32_process::{HandleWait, OwnedWin32Handle, wait_for_handle};
#[cfg(windows)]
use super::win32_query::query_job_process_ids;

#[test]
fn process_tree_requires_an_existing_absolute_program() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ManagedProcessTree>();

    assert!(matches!(
        ProcessTreeSpec::new("relative\\hlae.exe"),
        Err(PlatformError::InvalidInput(_))
    ));
    let missing = std::env::temp_dir().join("vibe-cs-missing-hlae.exe");
    assert!(matches!(
        ProcessTreeSpec::new(missing),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[cfg(windows)]
#[test]
fn process_tree_uses_dotnet_compatible_canonical_paths() {
    let spec = ProcessTreeSpec::new(std::env::current_exe().unwrap()).unwrap();
    assert!(
        !spec
            .program
            .as_os_str()
            .to_string_lossy()
            .starts_with(r"\\?\")
    );
    assert!(
        !spec
            .current_dir
            .as_os_str()
            .to_string_lossy()
            .starts_with(r"\\?\")
    );
}

#[cfg(windows)]
#[test]
fn process_tree_preserves_the_standard_windows_desktop_environment() {
    let spec = ProcessTreeSpec::new(std::env::current_exe().unwrap()).unwrap();
    let block = build_environment_block(&spec).unwrap();
    let entries = String::from_utf16_lossy(&block)
        .split('\0')
        .filter_map(|entry| entry.split_once('=').map(|(name, _)| name.to_owned()))
        .collect::<BTreeSet<_>>();

    for required in [
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "USERDOMAIN",
        "USERNAME",
        "USERPROFILE",
    ] {
        assert!(
            entries.contains(required),
            "managed desktop environment omitted {required}"
        );
    }
    assert!(
        !entries.contains("CODEX_THREAD_ID"),
        "unreviewed parent variables must remain excluded"
    );
}

#[test]
fn process_tree_rejects_controls_and_redacts_environment_values() {
    let executable = std::env::current_exe().unwrap();
    let spec = ProcessTreeSpec::new(executable)
        .unwrap()
        .arg("safe literal argument")
        .unwrap()
        .environment_override("USRLOCALCSGO", "secret configuration path")
        .unwrap();
    assert!(format!("{spec:?}").contains("USRLOCALCSGO"));
    assert!(!format!("{spec:?}").contains("secret configuration path"));
    assert!(matches!(
        spec.clone().arg("unsafe\nargument"),
        Err(PlatformError::InvalidInput(_))
    ));
    assert!(matches!(
        spec.environment_override("BAD=NAME", "value"),
        Err(PlatformError::InvalidInput(_))
    ));
    let executable = std::env::current_exe().unwrap();
    assert!(matches!(
        ProcessTreeSpec::new(executable)
            .unwrap()
            .environment_override("SYSTEMROOT", r"C:\untrusted"),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[cfg(not(windows))]
#[tokio::test]
async fn managed_process_tree_is_explicitly_unsupported_off_windows() {
    let executable = std::env::current_exe().unwrap();
    let spec = ProcessTreeSpec::new(executable).unwrap();
    let cancellation = ProcessCancellation::default();
    assert!(matches!(
        ManagedProcessTree::spawn(&spec, &cancellation),
        Err(PlatformError::Unsupported)
    ));
}

#[cfg(windows)]
#[test]
fn windows_argv_quoting_preserves_spaces_quotes_and_trailing_backslashes() {
    let cases = [
        ("", "\"\""),
        ("plain", "plain"),
        ("two words", "\"two words\""),
        (r#"say "hello""#, r#""say \"hello\"""#),
        (r"C:\path with space\", r#""C:\path with space\\""#),
    ];
    for (input, expected) in cases {
        let quoted = String::from_utf16(&quote_windows_argument(OsStr::new(input))).unwrap();
        assert_eq!(quoted, expected, "input {input:?}");
    }
}

#[cfg(windows)]
#[test]
fn pre_cancelled_tree_never_starts_a_primary_process() {
    let spec = ProcessTreeSpec::new(std::env::current_exe().unwrap()).unwrap();
    let cancellation = ProcessCancellation::default();
    cancellation.cancel();
    assert!(matches!(
        ManagedProcessTree::spawn(&spec, &cancellation),
        Err(PlatformError::Cancelled { process_id: None })
    ));
}

#[cfg(windows)]
#[test]
#[ignore = "spawns a nested Windows test process"]
fn managed_tree_exit_helper() {
    if std::env::var_os("VIBE_CS_MANAGED_EXIT_HELPER").is_none() {
        return;
    }
    assert!(
        std::env::var_os("CODEX_THREAD_ID").is_none(),
        "unlisted parent environment must not leak into the managed process"
    );
    assert!(
        std::env::var_os("USERPROFILE").is_some(),
        "the standard Windows desktop environment must remain available"
    );
    let expected_directory = PathBuf::from(
        std::env::var_os("VIBE_CS_EXPECTED_CURRENT_DIR").expect("expected current directory"),
    );
    assert_eq!(
        dunce::canonicalize(std::env::current_dir().unwrap()).unwrap(),
        expected_directory
    );
    std::process::exit(37);
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "spawns a real suspended Windows process and Job Object"]
async fn managed_tree_reports_primary_pid_and_exit_code() {
    let executable = std::env::current_exe().unwrap();
    let expected_directory = dunce::canonicalize(executable.parent().unwrap()).unwrap();
    let spec = nested_test_spec("managed_tree_exit_helper")
        .environment_override("VIBE_CS_MANAGED_EXIT_HELPER", "1")
        .unwrap()
        .environment_path_override("VIBE_CS_EXPECTED_CURRENT_DIR", expected_directory)
        .unwrap();
    let cancellation = ProcessCancellation::default();
    let tree = ManagedProcessTree::spawn(&spec, &cancellation).unwrap();
    assert_ne!(tree.primary_process_id(), 0);
    let outcome = tokio::time::timeout(Duration::from_secs(10), tree.wait(&cancellation))
        .await
        .expect("nested process wait timed out")
        .unwrap();
    assert_eq!(outcome.primary_process_id, tree.primary_process_id());
    assert_eq!(outcome.exit_code, 37);
    tree.close().unwrap();
}

#[cfg(windows)]
#[test]
#[ignore = "helper for the managed descendant Job Object smoke test"]
fn managed_tree_descendant_helper() {
    if std::env::var_os("VIBE_CS_MANAGED_DESCENDANT_HELPER").is_none() {
        return;
    }
    let system_root = std::env::var_os("SYSTEMROOT").expect("SYSTEMROOT baseline");
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let mut child = std::process::Command::new(ping)
        .args(["-t", "127.0.0.1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn ping descendant");
    let pid_file =
        PathBuf::from(std::env::var_os("VIBE_CS_MANAGED_PID_FILE").expect("managed PID file"));
    std::fs::write(pid_file, child.id().to_string()).expect("write descendant PID");
    let _ = child.wait();
}

#[cfg(windows)]
#[test]
#[ignore = "helper for the managed breakaway descendant smoke test"]
fn managed_tree_breakaway_descendant_helper() {
    if std::env::var_os("VIBE_CS_MANAGED_BREAKAWAY_HELPER").is_none() {
        return;
    }
    let system_root = std::env::var_os("SYSTEMROOT").expect("SYSTEMROOT baseline");
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let mut child = std::process::Command::new(ping)
        .args(["-t", "127.0.0.1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn breakaway ping descendant");
    let _ = child.wait();
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "spawns a breakaway ping.exe and proves it is tracked outside the Job Object"]
async fn managed_tree_tracks_an_exact_direct_breakaway_child_without_reparenting() {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    let spec = nested_test_spec("managed_tree_breakaway_descendant_helper")
        .environment_override("VIBE_CS_MANAGED_BREAKAWAY_HELPER", "1")
        .unwrap()
        .track_direct_child();
    let system_root = std::env::var_os("SYSTEMROOT").unwrap();
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let cancellation = ProcessCancellation::default();
    let tree = ManagedProcessTree::spawn(&spec, &cancellation).unwrap();
    let ping_process_id = tree
        .wait_for_unique_process(&ping, Duration::from_secs(10), &cancellation)
        .await
        .unwrap();
    // SAFETY: the PID was identity-checked and retained by the managed tree.
    let ping_handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            ping_process_id,
        )
    }
    .unwrap();
    let ping_handle = OwnedWin32Handle::new(ping_handle, "opening tracked ping").unwrap();
    let assigned_to_vibe_job = query_job_process_ids(tree.job.as_ref().expect("managed job"))
        .unwrap()
        .contains(&ping_process_id);
    assert!(
        !assigned_to_vibe_job,
        "a tracked HLAE game child must retain its native process context"
    );
    tree.close().unwrap();
    assert!(matches!(
        wait_for_handle(&ping_handle, 5_000).unwrap(),
        HandleWait::Signalled
    ));
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "spawns ping.exe and proves explicit close kills the complete Windows process tree"]
async fn managed_tree_finds_exact_descendant_and_close_kills_it() {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    let temporary = tempfile::tempdir().unwrap();
    let pid_file = temporary.path().join("ping.pid");
    let spec = nested_test_spec("managed_tree_descendant_helper")
        .environment_override("VIBE_CS_MANAGED_DESCENDANT_HELPER", "1")
        .unwrap()
        .environment_override("VIBE_CS_MANAGED_PID_FILE", pid_file.as_os_str())
        .unwrap();
    let system_root = std::env::var_os("SYSTEMROOT").unwrap();
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let cancellation = ProcessCancellation::default();
    let tree = ManagedProcessTree::spawn(&spec, &cancellation).unwrap();
    let ping_process_id = tree
        .wait_for_unique_process(&ping, Duration::from_secs(10), &cancellation)
        .await
        .unwrap();
    assert_ne!(ping_process_id, tree.primary_process_id());

    // SAFETY: the PID came from the bounded job membership query and access is read/wait only.
    let ping_handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            ping_process_id,
        )
    }
    .unwrap();
    let ping_handle = OwnedWin32Handle::new(ping_handle, "opening smoke-test ping").unwrap();
    tree.close().unwrap();
    assert!(matches!(
        wait_for_handle(&ping_handle, 5_000).unwrap(),
        HandleWait::Signalled
    ));
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "spawns ping.exe and proves cancellation kills the complete Windows process tree"]
async fn managed_tree_cancellation_kills_the_descendant() {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    let temporary = tempfile::tempdir().unwrap();
    let pid_file = temporary.path().join("cancel-ping.pid");
    let spec = nested_test_spec("managed_tree_descendant_helper")
        .environment_override("VIBE_CS_MANAGED_DESCENDANT_HELPER", "1")
        .unwrap()
        .environment_override("VIBE_CS_MANAGED_PID_FILE", pid_file.as_os_str())
        .unwrap();
    let system_root = std::env::var_os("SYSTEMROOT").unwrap();
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let cancellation = ProcessCancellation::default();
    let tree = ManagedProcessTree::spawn(&spec, &cancellation).unwrap();
    let ping_process_id = tree
        .wait_for_unique_process(&ping, Duration::from_secs(10), &cancellation)
        .await
        .unwrap();
    // SAFETY: the PID came from the bounded job membership query and access is read/wait only.
    let ping_handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            ping_process_id,
        )
    }
    .unwrap();
    let ping_handle = OwnedWin32Handle::new(ping_handle, "opening cancellation ping").unwrap();

    cancellation.cancel();
    assert!(matches!(
        tree.wait(&cancellation).await,
        Err(PlatformError::Cancelled {
            process_id: Some(process_id)
        }) if process_id == tree.primary_process_id()
    ));
    assert!(matches!(
        wait_for_handle(&ping_handle, 5_000).unwrap(),
        HandleWait::Signalled
    ));
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "spawns ping.exe and proves Drop kills the complete Windows process tree"]
async fn managed_tree_drop_kills_the_descendant() {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    let temporary = tempfile::tempdir().unwrap();
    let pid_file = temporary.path().join("drop-ping.pid");
    let spec = nested_test_spec("managed_tree_descendant_helper")
        .environment_override("VIBE_CS_MANAGED_DESCENDANT_HELPER", "1")
        .unwrap()
        .environment_override("VIBE_CS_MANAGED_PID_FILE", pid_file.as_os_str())
        .unwrap();
    let system_root = std::env::var_os("SYSTEMROOT").unwrap();
    let ping = PathBuf::from(system_root).join("System32").join("PING.EXE");
    let cancellation = ProcessCancellation::default();
    let tree = ManagedProcessTree::spawn(&spec, &cancellation).unwrap();
    let ping_process_id = tree
        .wait_for_unique_process(&ping, Duration::from_secs(10), &cancellation)
        .await
        .unwrap();
    // SAFETY: the PID came from the bounded job membership query and access is read/wait only.
    let ping_handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            ping_process_id,
        )
    }
    .unwrap();
    let ping_handle = OwnedWin32Handle::new(ping_handle, "opening drop-test ping").unwrap();

    drop(tree);
    assert!(matches!(
        wait_for_handle(&ping_handle, 5_000).unwrap(),
        HandleWait::Signalled
    ));
}

#[cfg(windows)]
fn nested_test_spec(helper: &str) -> ProcessTreeSpec {
    ProcessTreeSpec::new(std::env::current_exe().unwrap())
        .unwrap()
        .arg("--ignored")
        .unwrap()
        .arg("--exact")
        .unwrap()
        .arg(format!("managed_process_tree::tests::{helper}"))
        .unwrap()
        .arg("--nocapture")
        .unwrap()
}
