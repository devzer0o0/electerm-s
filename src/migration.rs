//! First import from Electerm. The adapter supplies only portable fields on a
//! private pipe. The signed app owns its Keychain entries, including readback.
use crate::{
    command_archive::{self, Record},
    model::{self, Bookmark, Visit},
    preferences, transport,
    workspace::{Workspace, unique_id},
};
use security_framework::passwords::{get_generic_password, set_generic_password};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

#[derive(Deserialize)]
struct Import {
    bookmarks: Vec<Entry>,
    groups: Vec<String>,
    #[serde(default, rename = "groupColors")]
    colors: BTreeMap<String, String>,
    history: Vec<Entry>,
    commands: Vec<Record>,
    config: Value,
}
#[derive(Deserialize)]
struct Entry {
    tab: Bookmark,
    #[serde(default)]
    steps: Vec<crate::login::Step>,
    #[serde(default)]
    password: String,
    #[serde(default, rename = "identity")]
    key: String,
    #[serde(default)]
    count: usize,
}
struct Secret {
    service: &'static str,
    id: String,
    data: Vec<u8>,
}
struct Plan {
    db: Workspace,
    secrets: Vec<Secret>,
    commands: usize,
    settings: usize,
}
fn portable(b: &mut Bookmark) -> Result<(), String> {
    b.options = Default::default();
    b.id.clear();
    b.login_id = None;
    b.agent_forward = false;
    b.x11 = false;
    b.shell.clear();
    b.ssh_config.clear();
    b.agent_path.clear();
    b.agent_identity.clear();
    b.ssh_tunnels.clear();
    if !b.private_key.is_empty()
        && (!Path::new(&b.private_key).is_absolute() || b.private_key.chars().any(char::is_control))
    {
        return Err("请检查私钥路径".into());
    }
    if !b.jump_host.is_empty()
        && (b.jump_host.starts_with('-')
            || !b
                .jump_host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@.-_:[]".contains(c)))
    {
        return Err("请检查跳板机".into());
    }
    b.validate()
}
impl Entry {
    fn normalize(&mut self) -> Result<(), String> {
        self.tab.keychain_key = !self.key.is_empty();
        if self.password.chars().any(char::is_control) {
            return Err("口令格式无效".into());
        }
        portable(&mut self.tab)
    }
    fn bind(mut self, secrets: &mut Vec<Secret>, history: bool) -> Result<Bookmark, String> {
        let tab = &mut self.tab;
        tab.id = if history {
            format!("visit-{}", unique_id())
        } else {
            unique_id()
        };
        if !self.password.is_empty() && tab.kind != "local" {
            secrets.push(Secret {
                service: transport::SERVICE,
                id: tab.id.clone(),
                data: self.password.into_bytes(),
            });
        }
        if tab.keychain_key {
            secrets.push(Secret {
                service: crate::identity::SERVICE,
                id: tab.id.clone(),
                data: crate::identity::encode(tab, &self.key)?,
            });
        }
        if !history {
            bind_steps(tab, &self.steps, secrets)?;
        }
        Ok(self.tab)
    }
}
fn bind_steps(
    b: &mut Bookmark,
    steps: &[crate::login::Step],
    secrets: &mut Vec<Secret>,
) -> Result<(), String> {
    let id = if steps.is_empty() {
        String::new()
    } else {
        let id = unique_id();
        secrets.push(Secret {
            service: crate::login::SERVICE,
            id: id.clone(),
            data: crate::login::encode(b, steps)?,
        });
        id
    };
    b.login_id = Some(id);
    Ok(())
}
impl Import {
    // A previous migration stored only a deduplicated script archive. It
    // cannot establish ownership. Match the original records, never the archive.
    fn upgrade(self, mut db: Workspace) -> Result<Plan, String> {
        let mut secrets = vec![];
        let mut seen = std::collections::HashSet::new();
        for mut entry in self.bookmarks {
            portable(&mut entry.tab)?;
            let src = &entry.tab;
            let mut candidates = db
                .bookmarks
                .iter_mut()
                .filter(|b| b.same_target(src) && b.title == src.title && b.group == src.group);
            let Some(b) = candidates.next() else { continue };
            if candidates.next().is_some() || !seen.insert(b.id.clone()) {
                return Err("存在同名同目标书签，无法唯一匹配登录脚本".into());
            }
            if b.login_id.is_some() {
                continue;
            }
            if b.description.is_empty() {
                b.description.clone_from(&src.description);
            }
            if b.remote_dir.is_empty() {
                b.remote_dir.clone_from(&src.remote_dir);
            }
            if b.term.is_empty() {
                b.term.clone_from(&src.term);
            }
            if b.font_family.is_empty() {
                b.font_family.clone_from(&src.font_family);
            }
            if b.env_lang.is_empty() {
                b.env_lang.clone_from(&src.env_lang);
            }
            b.font_size = b.font_size.or(src.font_size);
            b.keepalive_interval = b.keepalive_interval.or(src.keepalive_interval);
            b.ignore_keyboard_interactive |= src.ignore_keyboard_interactive;
            bind_steps(b, &entry.steps, &mut secrets)?;
        }
        Ok(Plan {
            db,
            secrets,
            commands: 0,
            settings: 0,
        })
    }
    fn prepare(self, mut db: Workspace, fresh: bool) -> Result<Plan, String> {
        let mut secrets = vec![];
        let settings = if fresh {
            preferences::import_appearance(&mut db.config, self.config)
        } else {
            0
        };
        for name in self.groups {
            if !name.trim().is_empty() && !db.groups.contains(&name) {
                db.groups.push(name);
            }
        }
        for (key, color) in self.colors {
            if db.groups.contains(&key) && rune::hex(&color).is_some() {
                db.group_colors.entry(key).or_insert(color);
            }
        }
        let original = db.bookmarks.len();
        for mut entry in self.bookmarks {
            entry.normalize()?;
            let tab = &entry.tab;
            if db.bookmarks[..original]
                .iter()
                .any(|b| b.same_target(tab) && b.title == tab.title && b.group == tab.group)
            {
                continue;
            }
            if !db.groups.contains(&tab.group) {
                db.groups.push(tab.group.clone());
            }
            db.bookmarks.push(entry.bind(&mut secrets, false)?);
        }
        let original = db.history.len();
        for mut entry in self.history {
            entry.normalize()?;
            let tab = &entry.tab;
            if db.history[..original]
                .iter()
                .any(|v| v.tab.same_target(tab) && v.tab.title == tab.title)
            {
                continue;
            }
            let count = entry.count;
            let mut matched = db
                .bookmarks
                .iter()
                .filter(|b| b.same_target(tab) && b.title == tab.title);
            let mut saved = matched.next().filter(|_| matched.next().is_none());
            if !entry.password.is_empty() {
                saved = saved.filter(|b| {
                    secrets.iter().any(|s| {
                        s.id == b.id
                            && s.service == transport::SERVICE
                            && s.data == entry.password.as_bytes()
                    })
                });
            }
            if tab.keychain_key {
                let encoded = crate::identity::encode(tab, &entry.key)?;
                saved = saved.filter(|b| {
                    secrets.iter().any(|s| {
                        s.id == b.id && s.service == crate::identity::SERVICE && s.data == encoded
                    })
                });
            }
            let tab = if let Some(b) = saved {
                entry.tab.id.clone_from(&b.id);
                entry.tab.group.clone_from(&b.group);
                entry.tab
            } else if !entry.password.is_empty() || tab.keychain_key {
                entry.bind(&mut secrets, true)?
            } else {
                entry.tab
            };
            db.history.push(Visit { tab, count });
        }
        let mut commands = 0;
        if db.archive_ids.is_empty() && !self.commands.is_empty() {
            commands = self.commands.iter().filter(|c| c.source.is_empty()).count();
            let encoded = serde_json::to_vec(&self.commands).map_err(|_| "无法编码命令历史")?;
            for chunk in encoded.chunks(2048) {
                let id = unique_id();
                db.archive_ids.push(id.clone());
                secrets.push(Secret {
                    service: command_archive::SERVICE,
                    id,
                    data: chunk.to_vec(),
                });
            }
        }
        Ok(Plan {
            db,
            secrets,
            commands,
            settings,
        })
    }
}

trait Vault {
    fn insert(&mut self, item: &Secret) -> Result<(), String>;
    fn matches(&self, item: &Secret) -> bool;
    fn remove(&mut self, item: &Secret) -> bool;
}
struct Keychain;
impl Vault for Keychain {
    fn insert(&mut self, item: &Secret) -> Result<(), String> {
        match get_generic_password(item.service, &item.id) {
            Err(e) if e.code() == -25300 => {}
            _ => return Err("钥匙串已存在同名记录或无法访问".into()),
        }
        set_generic_password(item.service, &item.id, &item.data)
            .map_err(|e| format!("无法写入钥匙串 ({})", e.code()))
    }
    fn matches(&self, item: &Secret) -> bool {
        get_generic_password(item.service, &item.id).is_ok_and(|v| v == item.data)
    }
    fn remove(&mut self, item: &Secret) -> bool {
        matches!(crate::access::delete_item(item.service, &item.id), Ok(true))
    }
}

impl Plan {
    fn commit(&self, path: &Path, vault: &mut impl Vault) -> Result<(), String> {
        let mut written = 0;
        let result = (|| {
            let parent = path.parent().ok_or("工作区目录无效")?;
            let stage = tempfile::tempdir_in(parent).map_err(|_| "无法创建迁移暂存目录")?;
            let staged = stage.path().join("workspace.json");
            model::write(&staged, &self.db).map_err(|_| "无法暂存工作区")?;
            let checked = Workspace::read(&staged).map_err(|_| "工作区校验失败")?;
            if serde_json::to_value(checked).ok() != serde_json::to_value(&self.db).ok() {
                return Err("写入数据与来源不符".into());
            }
            for secret in &self.secrets {
                vault.insert(secret)?;
                written += 1;
                if !vault.matches(secret) {
                    return Err("钥匙串回读不匹配".into());
                }
            }
            fs::rename(staged, path).map_err(|_| "无法发布迁移后的工作区".to_owned())
        })();
        if result.is_err() {
            let mut clean = true;
            for item in self.secrets[..written].iter().rev() {
                clean &= vault.remove(item);
            }
            if !clean {
                return Err("迁移中止，部分新增钥匙串记录未能清理".into());
            }
        }
        result
    }
}

pub fn run(path: &Path, mode: &str) -> Result<(), String> {
    // Reissue credentials under a new signing identity without overwriting
    // the current workspace, its Keychain records or an earlier staging file.
    let staged = path.with_file_name("workspace.pending.json");
    let path = if mode == "--stage-electerm" {
        if staged.symlink_metadata().is_ok() || !path.is_file() {
            return Err("需要已有工作区及空闲的迁移暂存路径".into());
        }
        &staged
    } else {
        path
    };
    let db = Workspace::read(path).map_err(|_| "原生工作区不可读")?;
    let input: Import = serde_json::from_reader(io::stdin().lock().take(16 * 1024 * 1024))
        .map_err(|_| "无效的迁移输入")?;
    let apply = matches!(
        mode,
        "--update-bookmarks" | "--import-electerm" | "--stage-electerm"
    );
    let plan = if matches!(mode, "--update-bookmarks" | "--check-bookmarks") {
        input.upgrade(db)?
    } else {
        input.prepare(db, !path.exists())?
    };
    if apply {
        if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() && !plan.secrets.is_empty() {
            return Err("隔离测试不会写钥匙串".into());
        }
        let _quiet =
            security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
                .map_err(|_| "无法以无弹窗模式访问钥匙串")?;
        plan.commit(path, &mut Keychain)?;
    }
    println!(
        "{}",
        json!({"applied":apply,"bookmarks":plan.db.bookmarks.len(),"groups":plan.db.groups.len(),
        "boundScripts":plan.db.bookmarks.iter().filter(|b|b.login_id.as_ref().is_some_and(|id|!id.is_empty())).count(),
        "newScripts":plan.secrets.iter().filter(|s|s.service==crate::login::SERVICE).count(),
        "matched":plan.db.bookmarks.iter().filter(|b|b.login_id.is_some()).count(),
        "visits":plan.db.history.len(),"commands":plan.commands,"settings":plan.settings,
        "keys":plan.secrets.iter().filter(|s|s.service==crate::identity::SERVICE).count(),
        "bookmarkedCredentials":plan.secrets.iter().filter(|s|s.service==transport::SERVICE && !s.id.starts_with("visit-")).count(),
        "credentials":plan.secrets.iter().filter(|s|s.service==transport::SERVICE).count()})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Store {
        values: BTreeMap<String, Vec<u8>>,
        fail: bool,
    }
    impl Vault for Store {
        fn insert(&mut self, s: &Secret) -> Result<(), String> {
            self.values.insert(s.id.clone(), s.data.clone());
            Ok(())
        }
        fn matches(&self, s: &Secret) -> bool {
            !(self.fail && self.values.len() == 2) && self.values.get(&s.id) == Some(&s.data)
        }
        fn remove(&mut self, s: &Secret) -> bool {
            self.values.remove(&s.id).is_some()
        }
    }
    fn sample() -> Import {
        let tab = json!({"id":"old","group":"dev","host":"demo.test","username":"qa","shell":"untrusted"});
        serde_json::from_value(json!({"groups":["dev"],"bookmarks":[{"tab":tab,"password":"sample-secret"}],
          "history":[{"tab":tab,"count":7}],"commands":[{"cmd":"sensitive中".repeat(450),"count":2}],
          "config":{"fontSize":18,"execMac":"/bin/false","restoreSessionOnStart":true,"leftSideBarIcons":["widgets","setting"]}})).unwrap()
    }
    #[test]
    fn verified_import_is_repeatable_and_keeps_secrets_out_of_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workspace.json");
        let plan = sample().prepare(Workspace::default(), true).unwrap();
        let mut vault = Store::default();
        plan.commit(&path, &mut vault).unwrap();
        let data = fs::read_to_string(&path).unwrap();
        for hidden in ["untrusted", "sample-secret", "sensitive", "/bin/false"] {
            assert!(!data.contains(hidden));
        }
        let db = Workspace::read(&path).unwrap();
        assert_eq!(db.config.font_size, 18.);
        assert!(!db.config.restore);
        assert_eq!(db.config.left_icons, ["setting"]);
        assert_eq!(db.bookmarks[0].id, db.history[0].tab.id);
        let archive: Vec<u8> = db
            .archive_ids
            .iter()
            .flat_map(|id| vault.values[id].iter().copied())
            .collect();
        let records: Vec<Record> = serde_json::from_slice(&archive).unwrap();
        assert_eq!(records[0].cmd, sample().commands[0].cmd);
        let again = sample().prepare(db, false).unwrap();
        assert!(again.secrets.is_empty());
        assert_eq!(again.db.history.len(), 1);
        assert_eq!(again.db.bookmarks.len(), 1);
    }
    #[test]
    fn upgrade_rebinds_exact_rows_without_recreating_history_or_replacing_secrets() {
        let mut db = sample().prepare(Workspace::default(), true).unwrap().db;
        let b = &mut db.bookmarks[0];
        b.login_id = None;
        let id = b.id.clone();
        b.description = "local edit".into();
        db.history.clear();
        let patch = || {
            let mut input = sample();
            let b = &mut input.bookmarks[0];
            b.tab.description = "old".into();
            b.tab.remote_dir = "/test".into();
            b.steps = vec![
                crate::login::Step::Command {
                    delay: 200,
                    script: "hidden".into()
                };
                2
            ];
            input
        };
        let plan = patch().upgrade(db).unwrap();
        assert_eq!(plan.secrets.len(), 1);
        assert_eq!(plan.secrets[0].service, crate::login::SERVICE);
        let b = &plan.db.bookmarks[0];
        assert_eq!(b.id, id);
        assert_eq!(b.description, "local edit");
        assert_eq!(b.remote_dir, "/test");
        assert!(plan.db.history.is_empty());
        assert_eq!(
            plan.secrets[0].data,
            crate::login::encode(b, &patch().bookmarks[0].steps).unwrap()
        );
        assert!(!serde_json::to_string(&plan.db).unwrap().contains("hidden"));
        assert!(patch().upgrade(plan.db).unwrap().secrets.is_empty());
        assert!(
            patch()
                .upgrade(Workspace::default())
                .unwrap()
                .db
                .bookmarks
                .is_empty()
        );
    }
    #[test]
    fn keychain_failure_rolls_back_before_replacing_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workspace.json");
        fs::write(&path, b"{}").unwrap();
        let mut vault = Store {
            fail: true,
            ..Default::default()
        };
        let plan = sample().prepare(Workspace::default(), false).unwrap();
        assert!(plan.commit(&path, &mut vault).is_err());
        assert!(vault.values.is_empty());
        assert_eq!(fs::read(path).unwrap(), b"{}");
    }
}
