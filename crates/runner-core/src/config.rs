use crate::model::Config;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join("apps.json")
}

pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

/// Missing files are a first launch. Other errors must never silently wipe settings.
pub fn load(dir: &Path) -> Result<Config> {
    let path = config_path(dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if std::fs::metadata(&path)?.permissions().mode() & 0o077 != 0 {
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                }
            }
            serde_json::from_str(&text).map_err(|e| {
                anyhow::anyhow!(
                    "Cannot load {}. Original file preserved. {e}",
                    path.display()
                )
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

/// Writes atomically (temp file + rename) so a crash cannot truncate the config.
pub fn save(dir: &Path, config: &Config) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("apps.{}.tmp", uuid::Uuid::new_v4()));
    let result = write_private(&tmp, &serde_json::to_vec_pretty(config)?)
        .and_then(|_| Ok(std::fs::rename(&tmp, config_path(dir))?));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn round_trip_and_corrupt_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), Config::default());
        let cfg = Config {
            apps: vec![App {
                id: "a".into(),
                name: "A".into(),
                path: "/x".into(),
                configs: vec![LaunchConfig {
                    id: "c".into(),
                    name: "API".into(),
                    folder: "api".into(),
                    profile_id: "spring-boot".into(),
                    values: Default::default(),
                    targets: Default::default(),
                    extra_env: Default::default(),
                }],
                wait_for_ready: true,
            }],
            groups: vec![],
            release_channel: ReleaseChannel::Dev,
            ..Default::default()
        };
        save(dir.path(), &cfg).unwrap();
        assert_eq!(load(dir.path()).unwrap(), cfg);
        std::fs::write(config_path(dir.path()), "{ not json").unwrap();
        assert!(load(dir.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(config_path(dir.path())).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn migrates_single_config_apps_and_groups() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            config_path(dir.path()),
            r#"{"apps":[{"id":"app-1","name":"Api","path":"/p","profileId":"spring-boot",
                "values":{"port":8081},"targets":{},"extraEnv":{"A":"b"}}],
               "groups":[{"id":"g","name":"All","appIds":["app-1"],"waitForReady":false}]}"#,
        )
        .unwrap();
        let cfg = load(dir.path()).unwrap();
        assert_eq!(cfg.release_channel, ReleaseChannel::Prod);
        assert!(!dir.path().join("apps.json.corrupt").exists());
        let app = &cfg.apps[0];
        assert_eq!(app.configs.len(), 1);
        let c = &app.configs[0];
        assert_eq!(
            (c.id.as_str(), c.profile_id.as_str(), c.folder.as_str()),
            ("app-1", "spring-boot", "")
        );
        assert_eq!(c.values["port"], 8081);
        assert_eq!(c.extra_env["A"], "b");
        assert_eq!(cfg.groups[0].config_ids, vec!["app-1"]);
        // saved back in the new format
        save(dir.path(), &cfg).unwrap();
        assert_eq!(load(dir.path()).unwrap(), cfg);
    }
}
