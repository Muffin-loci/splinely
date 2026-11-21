//! Golden migration files: `tests/migration_golden/NAME.input.json` (real files from
//! earlier versions where possible) must migrate to `NAME.expected.json` with
//! the report `NAME.report.json`. Files whose name contains `unknown` run with
//! `keep_unknown`. Regenerate with `SPLINELY_UPDATE_GOLDEN=1`.
use splinely_document::migration::{migrate_value, MigrateOptions, Revision};
use splinely_document::Project;
use std::path::Path;

fn golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/migration_golden")
        .join(name);
    if std::env::var_os("SPLINELY_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden {name}; run with SPLINELY_UPDATE_GOLDEN=1"));
    assert_eq!(expected, actual, "golden {name} differs");
}

#[test]
fn golden_files_migrate_to_the_current_model() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/migration_golden");
    let mut inputs: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".input.json").map(str::to_owned)
        })
        .collect();
    inputs.sort();
    assert!(inputs.len() >= 4);
    for name in inputs {
        let text = std::fs::read_to_string(dir.join(format!("{name}.input.json"))).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let options = MigrateOptions {
            keep_unknown: name.contains("unknown"),
        };
        let (project, report) =
            migrate_value(value.clone(), options).unwrap_or_else(|e| panic!("{name}: {e}"));
        golden(
            &format!("{name}.expected.json"),
            &(project.to_json().unwrap() + "\n"),
        );
        golden(
            &format!("{name}.report.json"),
            &(serde_json::to_string_pretty(&report).unwrap() + "\n"),
        );
        // The migrated file loads strictly and migrating again changes nothing.
        let again = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(again, project, "{name}");
        let (twice, report) =
            migrate_value(serde_json::to_value(&project).unwrap(), options).unwrap();
        assert_eq!(twice, project, "{name}");
        assert!(report.applied.is_empty(), "{name}: not idempotent");
        if report.warnings.is_empty() {
            assert_eq!(report.detected_revision, Revision::Current);
        }
    }
}

#[test]
fn normal_loading_rejects_unknown_fields_but_migrate_can_keep_them() {
    let text = r#"{"schemaVersion":1,"nodes":[{"id":"a","kind":{"type":"rect","x":0,"y":0,"width":1,"height":1},"glow":1}]}"#;
    let error = Project::from_json(text).unwrap_err();
    assert!(
        error.0.contains("Unsupported field at /nodes/0/glow"),
        "{error}"
    );
    let value: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(
        migrate_value(value.clone(), MigrateOptions::default())
            .unwrap_err()
            .code,
        "unknown_field"
    );
    let (project, report) = migrate_value(value, MigrateOptions { keep_unknown: true }).unwrap();
    assert_eq!(report.preserved_unknown, ["/nodes/0/glow"]);
    assert_eq!(project.preserved["/nodes/0/glow"], 1);
    // Kept data round-trips through both encodings and stays inert.
    let binary = project.to_binary().unwrap();
    assert_eq!(Project::from_bytes(&binary).unwrap(), project);
}

#[test]
fn preserved_data_is_bounded() {
    let mut project = Project::default();
    project
        .preserved
        .insert("/x".into(), serde_json::json!("y".repeat(2 * 1024 * 1024)));
    assert!(project.validate().unwrap_err().0.contains("1 MiB"));
    project.preserved.clear();
    project
        .preserved
        .insert("not-a-pointer".into(), serde_json::json!(1));
    assert!(project.validate().is_err());
    project.preserved.clear();
    for i in 0..300 {
        project
            .preserved
            .insert(format!("/k{i}"), serde_json::json!(i));
    }
    assert!(project.validate().is_err());
}

#[test]
fn newer_schema_versions_are_refused_with_a_hint() {
    let value = serde_json::json!({"schemaVersion": 2});
    let error = migrate_value(value, MigrateOptions::default()).unwrap_err();
    assert_eq!(error.code, "unsupported_schema");
    assert!(error.message.contains("update Splinely"));
}
