//! A single local writer (flock + App::writer), one PostgreSQL intent, one
//! same-device rename. The intent is deleted *inside* the metadata transaction.
//! A recovery SELECT FOR UPDATE therefore waits even for an ambiguous COMMIT.
use crate::{Service, conflict};
use anyhow::{Context, Result, ensure};
use deadpool_postgres::Client;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tokio::process::Command;
use uuid::Uuid;

pub enum Movement {
    Create(Uuid),
    Delete(Uuid),
    Restore(Uuid, Uuid),
}
use Movement::*;

fn sync_parent(p: &Path) -> Result<()> {
    File::open(p.parent().unwrap())?.sync_all()?;
    Ok(())
}

fn check_dir(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "not a real directory: {}",
        path.display()
    );
    Ok(())
}

fn move_dir(old: &Path, new: &Path) -> Result<()> {
    check_dir(old)?;
    renameat_with(CWD, old, CWD, new, RenameFlags::NOREPLACE)?;
    sync_parent(new)?;
    sync_parent(old)
}

impl Movement {
    fn fields(&self) -> (&'static str, Option<Uuid>, Uuid) {
        match *self {
            Create(id) => ("create", None, id),
            Delete(id) => ("delete", Some(id), id),
            Restore(src, dst) => ("restore", Some(src), dst),
        }
    }
    fn paths(&self, root: &Path) -> (Option<PathBuf>, PathBuf) {
        let live = |id: Uuid| root.join("live").join(id.to_string());
        let trash = |id: Uuid| root.join("trash").join(id.to_string());
        match *self {
            Create(id) => (None, live(id)),
            Delete(id) => (Some(live(id)), trash(id)),
            Restore(src, dst) => (Some(trash(src)), live(dst)),
        }
    }
    pub async fn prepare(&self, app: &Service, db: &Client) -> Result<()> {
        let (kind, src, dst) = self.fields();
        let (old, new) = self.paths(&app.root);
        if let Some(old) = old {
            check_dir(&old)?;
        }
        if new.try_exists()? {
            return conflict("移動先に既存データがあります");
        }
        db.execute(
            "INSERT INTO movement(kind,source,destination) VALUES($1,$2,$3)",
            &[&kind, &src, &dst],
        )
        .await?;
        Ok(())
    }
    pub async fn perform(&self, app: &Service) -> Result<()> {
        let (old, new) = self.paths(&app.root);
        if matches!(self, Delete(_)) {
            // Quiesce writers, including already authenticated IMAP clients.
            app.control("pause", None).await?;
        }
        if let Some(old) = old {
            move_dir(&old, &new)?;
        } else {
            fs::create_dir(&new)?;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o2770))?;
            File::open(&new)?.sync_all()?;
            sync_parent(&new)?;
        }
        Ok(())
    }
    fn undo(&self, root: &Path) -> Result<()> {
        let (old, new) = self.paths(root);
        if new.try_exists()? {
            if let Some(old) = &old {
                move_dir(&new, old)?;
            } else {
                // Never recursively remove unexpected data during rollback.
                fs::remove_dir(&new)?;
            }
        }
        if let Some(old) = old {
            check_dir(&old)?;
            sync_parent(&old)?;
        }
        sync_parent(&new)
    }
}

impl crate::Service {
    pub async fn control(&self, action: &str, id: Option<Uuid>) -> Result<()> {
        if self.standalone {
            match action {
                "purge" => {
                    fs::remove_dir_all(self.root.join("trash").join(id.unwrap().to_string()))?
                }
                "apply" => anyhow::bail!("standalone mode"),
                _ => {}
            }
            return Ok(());
        }
        let mut cmd = Command::new("/usr/bin/sudo");
        cmd.args(["-n", "/usr/local/libexec/mycarrier-control", action]);
        if let Some(id) = id {
            cmd.arg(id.to_string());
        }
        ensure!(cmd.status().await?.success(), "control {action} failed");
        Ok(())
    }

    pub async fn recover(&self, db: &mut Client) -> Result<()> {
        let tx = db.transaction().await?;
        if let Some(r) = tx
            .query_opt(
                "SELECT kind,source,destination FROM movement FOR UPDATE",
                &[],
            )
            .await?
        {
            let dst = r.get(2);
            let op = match r.get::<_, &str>(0) {
                "create" => Create(dst),
                "delete" => Delete(dst),
                "restore" => Restore(r.get(1), dst),
                _ => anyhow::bail!("unknown journal operation"),
            };
            op.undo(&self.root).context("undo mailbox operation")?;
            tx.execute("DELETE FROM movement", &[]).await?;
        }
        tx.commit().await?;
        if !self.standalone && Path::new("/run/mycarrier-resume").try_exists()? {
            self.control("resume", None).await?;
        }
        Ok(())
    }

    pub async fn maintain(&self) -> Result<()> {
        let _guard = self.writer.lock().await;
        let mut db = self.pool.get().await?;
        self.recover(&mut db).await?;
        let rows = db
            .query(
                "SELECT id FROM trash WHERE deleted_at <= clock_timestamp() - interval '168 hours'",
                &[],
            )
            .await?;
        let mut failures = 0;
        for r in rows {
            let id: Uuid = r.get(0);
            if let Err(e) = self.purge(&mut db, id).await {
                failures += 1;
                eprintln!("purge {id}: {e:#}");
            }
        }
        ensure!(failures == 0, "{failures} purge failures");
        Ok(())
    }

    async fn purge(&self, db: &mut Client, id: Uuid) -> Result<()> {
        let dir = self.root.join("trash").join(id.to_string());
        // Expired rows cannot be restored. A partial removal is retried.
        if dir.try_exists()? {
            check_dir(&dir)?;
            self.control("purge", Some(id)).await?;
        }
        ensure!(!dir.try_exists()?);
        sync_parent(&dir)?;
        let tx = db.transaction().await?;
        tx.execute("DELETE FROM trash WHERE id=$1", &[&id]).await?;
        tx.execute("UPDATE revision SET version=version+1", &[])
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

impl Service {
    pub async fn browse(&self, id: Uuid, offset: usize) -> Result<serde_json::Value> {
        let _guard = self.writer.lock().await;
        let mut db = self.pool.get().await?;
        self.recover(&mut db).await?;
        if db.query_opt("SELECT 1 FROM trash WHERE id=$1 AND deleted_at > clock_timestamp()-interval '168 hours'", &[&id]).await?.is_none(){
            return Err(crate::problem(410,"復元期限を過ぎたか、ゴミ箱にありません"))
        }
        let dir = self.root.join("trash").join(id.to_string());
        check_dir(&dir)?;
        let mut cmd = if self.standalone {
            let mut c = Command::new(std::env::current_exe()?);
            c.current_dir(dir).arg("preview");
            c
        } else {
            let mut c = Command::new("/usr/bin/sudo");
            c.args([
                "-n",
                "/usr/local/libexec/mycarrier-control",
                "preview",
                &id.to_string(),
            ]);
            c
        };
        let out = cmd.arg(offset.to_string()).output().await?;
        ensure!(out.status.success(), "preview failed");
        Ok(serde_json::from_slice(&out.stdout)?)
    }
}

// Run from the selected mailbox with the unprivileged mail UID. No client
// filenames, no HTML rendering, no symlink traversal, bounded page and previews.
pub fn preview(offset: usize) -> Result<()> {
    use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
    use serde_json::json;
    use std::io::Read;
    let mail = Path::new("Maildir");
    let mut paths = Vec::new();
    if mail.try_exists()? {
        check_dir(mail)?;
        let mut folders = vec![mail.to_owned()];
        for f in fs::read_dir(mail)? {
            let f = f?;
            if f.file_type()?.is_dir() && f.file_name().as_encoded_bytes().starts_with(b".") {
                folders.push(f.path());
            }
        }
        for folder in folders {
            for sub in ["cur", "new"] {
                let p = folder.join(sub);
                if !p.try_exists()? {
                    continue;
                }
                check_dir(&p)?;
                for entry in fs::read_dir(p)? {
                    let entry = entry?;
                    if entry.file_type()?.is_file() {
                        paths.push(entry.path());
                    }
                }
            }
        }
    }
    paths.sort_unstable();
    let mut messages = Vec::new();
    for path in paths.iter().rev().skip(offset).take(20) {
        let f = File::from(openat2(
            CWD,
            path,
            OFlags::RDONLY | OFlags::NONBLOCK,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )?);
        let size = f.metadata()?.len();
        let mut bytes = Vec::new();
        f.take(8192).read_to_end(&mut bytes)?;
        let folder = path
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        messages.push(json!({"folder":if folder=="Maildir"{"INBOX"}else{&folder},
            "size":size,"name":path.file_name().unwrap().to_string_lossy(),"preview":String::from_utf8_lossy(&bytes)}));
    }
    println!("{}", json!({"total":paths.len(),"messages":messages}));
    Ok(())
}
