//! Exercise process-wide role and home selection in disposable child processes.
#![cfg(unix)]
use husk_context::memory::MemoryStore;
use husk_host::profile;
use std::{path::PathBuf, process::Command};

#[test]
fn managed_roles_share_one_home_but_only_the_owner_opens_memory() {
    if let Some(home) = std::env::var_os("HUSK_TEST_PRIVATE_HOME") {
        let home = PathBuf::from(home);
        let root = home.join(".husk");
        assert_eq!(husk_private_fs::home_root().unwrap(), root);
        let data = root.join("data");
        let config = root.join("config");
        let custom = home.join("editor/custom-config");
        // A configuration path may be requested just like any other directory.
        // Validating it does not install a grant or transfer profile ownership.
        let project = home.join("project");
        let project_state = home.join("sibling/.husk");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&project_state).unwrap();
        assert_eq!(husk_ipc::managed::workspace(&home).unwrap(), home);
        assert_eq!(husk_ipc::managed::workspace(&root).unwrap(), root);
        assert_eq!(husk_ipc::managed::workspace(&project).unwrap(), project);
        assert!(!project.join(".husk").exists());
        std::os::unix::fs::symlink(&root, project.join(".husk")).unwrap();
        assert!(husk_ipc::managed::workspace(&project).is_err());
        std::fs::remove_file(project.join(".husk")).unwrap();
        let keys = home.join(".ssh");
        std::fs::create_dir_all(&keys).unwrap();
        for path in [&home, &root, &data, &config, &project_state, &keys] {
            assert_eq!(
                husk_host::link_policy::validate(path, &project).unwrap(),
                path.canonicalize().unwrap()
            );
        }

        if std::env::var_os("AGENT_SESSION_DB").is_some() {
            assert!(profile::install_core().is_err());
            assert!(profile::install_client().is_err());
            return;
        }
        if std::env::var_os("HUSK_TEST_CLIENT").is_some() {
            assert_eq!(profile::install_client().unwrap(), ".husk");
            assert!(profile::install_core().is_err());
            assert!(profile::install_shared_models(&root).is_err());
            assert_eq!(profile::model_dir(&config), config);
            return;
        }
        assert_eq!(profile::install_core().unwrap(), ".husk");
        assert!(profile::install_client().is_err());
        assert!(profile::install_shared_models(&custom).is_err());
        profile::install_shared_models(&root).unwrap();
        assert_eq!(profile::model_dir(&config), root);
        assert_eq!(profile::model_dir(&custom), custom);
        assert_eq!(profile::workspace_dir_name(), ".husk");
        let err = MemoryStore::open(&data.join("memory.db"), &home)
            .err()
            .unwrap();
        assert!(err.contains("占用"), "{err}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let root = home.join(".husk");
    let data = root.join("data");
    husk_private_fs::private_dir(&data).unwrap();
    husk_private_fs::private_dir(&root.join("config")).unwrap();
    let db = MemoryStore::open(&data.join("memory.db"), &home).unwrap();
    db.set_persona("theme", "shared").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .env("HOME", &home)
        .env("HUSK_TEST_PRIVATE_HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("HUSK_TEST_CLIENT")
        .env_remove("AGENT_SESSION_DB");
    assert!(child.status().unwrap().success());
    assert!(child
        .env("HUSK_TEST_CLIENT", "1")
        .status()
        .unwrap()
        .success());
    assert!(child
        .env("AGENT_SESSION_DB", &data)
        .status()
        .unwrap()
        .success());
    assert_eq!(db.persona("theme").unwrap().as_deref(), Some("shared"));
    for nested in ["husk-core", "husk-core-dev", "dev"] {
        assert!(!root.join(nested).exists());
    }
}
