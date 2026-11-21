//! The v1 C ABI end to end with a real shared library built from
//! `tests/fixtures/echo_plugin.c` (skipped when no C compiler is installed).
use splinely_native_plugin::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn build(dir: &Path) -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = dir.join(if cfg!(target_os = "macos") {
        "libecho.dylib"
    } else {
        "libecho.so"
    });
    let status = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .args(["-shared", "-fPIC", "-O1", "-I"])
        .arg(root.join("include"))
        .arg("-o")
        .arg(&out)
        .arg(root.join("tests/fixtures/echo_plugin.c"))
        .status()
        .ok()?;
    status.success().then_some(out)
}

#[test]
fn consent_pinning_handshake_and_validated_output() {
    if cfg!(windows) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let Some(library) = build(dir.path()) else {
        eprintln!("SKIP: no C compiler");
        return;
    };
    let store_path = dir.path().join("store.json");
    let mut store = TrustStore::load(&store_path).unwrap();
    // Not pinned: nothing is loaded.
    assert_eq!(load(&library, &store).err().unwrap().code, "not_trusted");
    let info = inspect(&library, &store).unwrap();
    assert_eq!(
        info.format,
        if cfg!(target_os = "macos") {
            "mach-o"
        } else {
            "elf"
        }
    );
    assert!(!info.trusted);
    // The user must type the hash they reviewed.
    let wrong = format!("sha256:{}", "0".repeat(64));
    assert_eq!(
        store.trust(&library, &wrong).unwrap_err().code,
        "hash_mismatch"
    );
    assert_eq!(
        store.trust(&library, "nope").unwrap_err().code,
        "invalid_hash"
    );
    store
        .trust(&library, &info.sha256.to_uppercase().replace("SHA256:", ""))
        .unwrap();
    store.save(&store_path).unwrap();
    let store = TrustStore::load(&store_path).unwrap();
    assert!(store.contains(&info.sha256));

    let plugin = load(&library, &store).unwrap();
    assert_eq!(plugin.id, "echo");
    assert_eq!(plugin.commands, ["echo", "rename", "garbage", "flood"]);
    let project: splinely_document::Project =
        splinely_document::Project::from_json(include_str!("../../../examples/demo.splinely.json"))
            .unwrap();
    assert_eq!(plugin.run(&project, "echo").unwrap(), project);
    assert_eq!(
        plugin.run(&project, "rename").unwrap().name,
        "Renamed by native plugin"
    );
    assert_eq!(
        plugin.run(&project, "garbage").unwrap_err().code,
        "invalid_output"
    );
    assert_eq!(
        plugin.run(&project, "flood").unwrap_err().code,
        "output_too_large"
    );
    assert_eq!(
        plugin.run(&project, "rm-rf").unwrap_err().code,
        "unknown_command"
    );
    drop(plugin);

    // A changed file no longer matches its pin.
    let mut bytes = std::fs::read(&library).unwrap();
    bytes.push(0);
    std::fs::write(&library, bytes).unwrap();
    assert_eq!(load(&library, &store).err().unwrap().code, "not_trusted");
}

#[test]
fn libraries_without_the_entry_point_are_refused() {
    if cfg!(windows) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.c");
    std::fs::write(&source, "int unrelated(void) { return 1; }\n").unwrap();
    let out = dir.path().join("libempty.so");
    let ok = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&out)
        .arg(&source)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("SKIP: no C compiler");
        return;
    }
    let mut store = TrustStore::default();
    let hash = inspect(&out, &store).unwrap().sha256;
    store.trust(&out, &hash).unwrap();
    assert_eq!(load(&out, &store).err().unwrap().code, "bad_handshake");
}

#[test]
fn hashes_are_normalized() {
    let hex = "A".repeat(64);
    assert_eq!(
        normalize_hash(&hex).unwrap(),
        format!("sha256:{}", "a".repeat(64))
    );
    assert!(normalize_hash("sha256:xyz").is_err());
}
