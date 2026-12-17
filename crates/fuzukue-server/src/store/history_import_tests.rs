use super::{import_history, Store, DATABASE};
use std::fs;

// Exercise the same schema and disk reader as the client without starting GPUI.
#[path = "../../../fuzukue/src/client/font_preferences.rs"]
mod font_preferences;
#[path = "../../../fuzukue/src/client/preferences.rs"]
mod preferences;

#[test]
fn staged_fonts_load_with_client_preferences() -> anyhow::Result<()> {
    use font_preferences::{FontChoice, Preferences, SIZES};

    let fixture = tempfile::tempdir()?;
    let parent = fixture.path().canonicalize()?;
    let root = parent.join("windows");
    let home = root.join("server");
    fs::create_dir_all(&home)?;
    drop(Store::open(&home.join(DATABASE))?);
    let expected = Preferences {
        ui: FontChoice {
            family: Some("Fixture UI".into()),
            size: Some(SIZES[3]),
        },
        editing: FontChoice {
            family: Some("テスト Mono".into()),
            size: Some(SIZES[4]),
        },
    };
    preferences::save(&Preferences::path(&root.join("client-state")), &expected)?;

    let stage = parent.join("stage");
    import_history(&root, &stage, true, None, false)?;
    assert_eq!(
        Preferences::load(&stage.join("data/profile")),
        Some(expected)
    );
    Ok(())
}

#[test]
fn snapshot_without_optional_desk_state_still_imports() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let parent = fixture.path().canonicalize()?;
    let root = parent.join("windows");
    let home = root.join("server");
    fs::create_dir_all(&home)?;
    let source = Store::open(&home.join(DATABASE))?;
    source.write(|tx| Ok(tx.execute_batch(
        "DROP TABLE desk_compactions; DROP TABLE research_events;
         DROP TABLE research_handoffs; DROP TABLE research_questions;"
    )?))?;
    drop(source);
    import_history(&root, &parent.join("stage"), true, None, false)?;
    Ok(())
}

#[test]
fn research_history_import_carries_only_explicit_chat() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let parent = fixture.path().canonicalize()?;
    let root = parent.join("windows");
    let home = root.join("server");
    fs::create_dir_all(&home)?;
    let source = Store::open(&home.join(DATABASE))?;
    let thread = source.create("Synthetic")?.id;
    let private = serde_json::from_str(r#"{"text":"private","open_points":["unshared"]}"#)?;
    source.save_question(&thread, "q", 0, &private)?;
    source.admit_post(&thread, "post", "shared", &[], Some(("q", 1)))?;
    drop(source);

    let stage = parent.join("stage");
    import_history(&root, &stage, true, None, false)?;
    let imported = Store::open(&stage.join("data/server").join(DATABASE))?;
    assert!(imported.list_questions(&thread, "")?.unwrap().0.is_empty());
    let transcript = serde_json::to_string(&imported.get(&thread)?)?;
    assert!(transcript.contains("shared") && !transcript.contains("private"));
    assert!(Store::open(&home.join(DATABASE))?.get_question(&thread, "q", 0)?.is_some());
    Ok(())
}
