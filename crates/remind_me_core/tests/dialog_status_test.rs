//! `dialog_status::status` on a database with and without a dialog store (#1650).

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::capture::auto_capture;
use remind_me_core::dialog_shadow::ENV;
use remind_me_core::dialog_status::status;
use remind_me_core::{AutoCaptureInput, Database};
use std::sync::Mutex;

/// The shadow flag is process-global.
static LOCK: Mutex<()> = Mutex::new(());

fn capture(db: &Database) -> String {
    let input = AutoCaptureInput {
        conversation: "user: hi\nassistant: noted".into(),
        summary: "About hi.".into(),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    };
    auto_capture(&db.store(), &input).unwrap().dialog_id
}

fn fresh() -> Database {
    let dir = std::env::temp_dir().join(format!("rrm_status_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    Database::open(dir.join("remind_me.db")).unwrap()
}

#[test]
fn no_dialog_store_is_none_and_a_shadowed_capture_makes_one() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let db = fresh();
    test_env::set_var(ENV, "0");
    capture(&db);
    assert_eq!(status(&db.store()).unwrap(), None);

    test_env::set_var(ENV, "1");
    let id = capture(&db);
    test_env::set_var(ENV, "0");
    let found = status(&db.store()).unwrap().unwrap();
    assert_eq!(found.total_rows, 1);
    assert_eq!(found.newest.unwrap().id, id);
    assert_eq!(found.oldest.unwrap().id, id);
}
