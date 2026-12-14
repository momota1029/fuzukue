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
fn snapshot_without_optional_compaction_state_still_imports() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let parent = fixture.path().canonicalize()?;
    let root = parent.join("windows");
    let home = root.join("server");
    fs::create_dir_all(&home)?;
    let source = Store::open(&home.join(DATABASE))?;
    source.write(|tx| Ok(tx.execute_batch("DROP TABLE desk_compactions")?))?;
    drop(source);
    import_history(&root, &parent.join("stage"), true, None, false)?;
    Ok(())
}
