use crate::{
    conflict, dkim,
    dns::Policy,
    invalid, problem,
    routing::{INTERNAL, RuleInput, address, hostname},
    storage::Movement,
};
use anyhow::{Result, ensure};
use argon2::{
    Argon2, PasswordHasher,
    password_hash::{SaltString, rand_core::OsRng},
};
use deadpool_postgres::{Client, Transaction};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    email: String,
    password: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Domain {
    name: String,
    #[serde(default)]
    dns: Policy,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    ids: Vec<Uuid>,
}

pub fn parse<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| problem(400, "JSON の項目・型を確認してください"))
}

fn require_row(count: u64) -> Result<()> {
    if count == 0 {
        return Err(problem(404, "指定されたデータは存在しません"));
    }
    Ok(())
}

async fn password_hash(password: String) -> Result<String> {
    if !(12..=256).contains(&password.len()) || password.contains(['\0', '\n', '\r']) {
        return invalid("パスワードは12〜256バイトで指定してください");
    }
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default().hash_password(password.as_bytes(), &salt)?;
        Ok(format!("{{ARGON2ID}}{hash}"))
    })
    .await?
}

enum Change {
    Account(String, Option<String>),
    Domain(String, Value),
    GenerateDkim(dkim::Generate),
    DeleteDkim,
    Rule(RuleInput),
    Order(Vec<Uuid>),
    Delete(String),
    Apply,
}

struct Request {
    id: Uuid,
    create: bool,
    movement: Option<Movement>,
    change: Change,
}

impl Request {
    async fn new(method: &str, path: &str, data: &[u8]) -> Result<Self> {
        let parts: Vec<_> = path.split('/').collect();
        let create = method == "POST";
        let mut id = Uuid::new_v4();
        let mut movement = None;
        let uuid = |s: &str| Uuid::parse_str(s).map_err(|_| problem(400, "UUID が不正です"));
        let change = match (method, parts.as_slice()) {
            ("POST", ["apply"]) => Change::Apply,
            ("PUT", ["rules", "order"]) => Change::Order(parse::<Order>(data)?.ids),
            ("DELETE", [table @ ("accounts" | "rules" | "domains"), s]) => {
                id = uuid(s)?;
                if *table == "accounts" {
                    movement = Some(Movement::Delete(id));
                }
                Change::Delete(table.to_string())
            }
            ("POST", ["accounts"])
            | ("POST", ["trash", _, "restore"])
            | ("PUT", ["accounts", _]) => {
                let input: Account = parse(data)?;
                let email = address(&input.email)?;
                if !create {
                    id = uuid(parts[1])?;
                } else if parts[0] == "trash" {
                    movement = Some(Movement::Restore(uuid(parts[1])?, id));
                } else {
                    movement = Some(Movement::Create(id));
                }
                let hash = match input.password {
                    Some(p) => Some(password_hash(p).await?),
                    None if !create => None,
                    _ => return invalid("パスワードが必要です"),
                };
                Change::Account(email, hash)
            }
            ("POST", ["domains", s, "dkim"]) => {
                id = uuid(s)?;
                Change::GenerateDkim(parse(data)?)
            }
            ("DELETE", ["domains", s, "dkim"]) => {
                id = uuid(s)?;
                Change::DeleteDkim
            }
            ("POST", ["domains"]) | ("PUT", ["domains", _]) => {
                let mut d: Domain = parse(data)?;
                d.dns.dkim = dkim::normalize(&d.dns.dkim)?;
                let name = hostname(&d.name)?;
                if name == INTERNAL {
                    return invalid("内部配送用の予約ドメインです");
                }
                d.dns.validate(&name)?;
                if !create {
                    id = uuid(parts[1])?;
                }
                Change::Domain(name, serde_json::to_value(d.dns)?)
            }
            ("POST", ["rules"]) | ("PUT", ["rules", _]) => {
                if !create {
                    id = uuid(parts[1])?;
                }
                Change::Rule(parse(data)?)
            }
            _ => return Err(problem(404, "操作が存在しません")),
        };
        Ok(Self {
            id,
            create,
            movement,
            change,
        })
    }

    async fn check(&self, db: &Client) -> Result<()> {
        match self.movement {
            Some(Movement::Delete(id)) => {
                if db
                    .query_opt("SELECT 1 FROM accounts WHERE id=$1", &[&id])
                    .await?
                    .is_none()
                {
                    require_row(0)?;
                }
            }
            Some(Movement::Restore(src, _)) => {
                if db
                    .query_opt(
                        "SELECT 1 FROM trash WHERE id=$1 AND deleted_at > \
                            clock_timestamp()-interval '168 hours'",
                        &[&src],
                    )
                    .await?
                    .is_none()
                {
                    return Err(problem(410, "ゴミ箱にないか、復元期限を過ぎています"));
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn execute(&mut self, tx: &Transaction<'_>, reply: &mut Value) -> Result<()> {
        let id = self.id;
        match &mut self.change {
            Change::Account(email, hash) => {
                if self.create {
                    if let Some(Movement::Restore(src, _)) = self.movement {
                        require_row(
                            tx.execute(
                                "DELETE FROM trash WHERE id=$1 AND deleted_at > \
                            clock_timestamp()-interval '168 hours'",
                                &[&src],
                            )
                            .await?,
                        )?;
                    }
                    tx.execute(
                        "INSERT INTO accounts(id,email,password) VALUES($1,$2,$3)",
                        &[&id, email, hash],
                    )
                    .await?;
                } else {
                    require_row(
                        tx.execute(
                            "UPDATE accounts SET email=$2,password=coalesce($3,password) WHERE \
                            id=$1",
                            &[&id, email, hash],
                        )
                        .await?,
                    )?;
                }
            }
            Change::Delete(table) => match table.as_str() {
                "accounts" => require_row(
                    tx.execute(
                        "WITH old AS (DELETE FROM accounts WHERE id=$1 RETURNING id,email) \
                            INSERT INTO trash(id,email) SELECT id,email FROM old",
                        &[&id],
                    )
                    .await?,
                )?,
                "domains" => require_row(
                    tx.execute("DELETE FROM domains WHERE id=$1", &[&id])
                        .await?,
                )?,
                _ => require_row(tx.execute("DELETE FROM rules WHERE id=$1", &[&id]).await?)?,
            },
            Change::GenerateDkim(input) => {
                reply["dkim_record"] = dkim::create(tx, id, input).await?
            }
            Change::DeleteDkim => dkim::delete(tx, id).await?,
            Change::Domain(name, dns) => {
                if self.create {
                    tx.execute(
                        "INSERT INTO domains(id,name,dns) VALUES($1,$2,$3)",
                        &[&id, name, dns],
                    )
                    .await?;
                } else {
                    dkim::preserve(tx, id, name, dns).await?;
                    if tx
                        .query_opt(
                            "SELECT 1 FROM domains WHERE id=$1 AND name<>$2 AND EXISTS (SELECT 1 \
                            FROM rules WHERE domain_id=$1)",
                            &[&id, name],
                        )
                        .await?
                        .is_some()
                    {
                        return conflict(
                            "ドメイン名の変更前に関連ルールを移動または削除してください",
                        );
                    }
                    require_row(
                        tx.execute(
                            "UPDATE domains SET name=$2,dns=$3 WHERE id=$1",
                            &[&id, name, dns],
                        )
                        .await?,
                    )?;
                }
            }
            Change::Rule(r) => {
                let domain = tx
                    .query_opt("SELECT name FROM domains WHERE id=$1", &[&r.domain_id])
                    .await?
                    .ok_or_else(|| problem(400, "ドメインが存在しません"))?;
                r.validate(domain.get(0))?;
                if self.create {
                    tx.execute(
                        "INSERT INTO rules(id,domain_id,kind,pattern,priority) SELECT \
                            $1,$2,$3,$4,coalesce(max(priority),0)+1 FROM rules",
                        &[&id, &r.domain_id, &r.kind, &r.pattern],
                    )
                    .await?;
                } else {
                    require_row(
                        tx.execute(
                            "UPDATE rules SET domain_id=$2,kind=$3,pattern=$4 WHERE id=$1",
                            &[&id, &r.domain_id, &r.kind, &r.pattern],
                        )
                        .await?,
                    )?;
                    tx.execute("DELETE FROM targets WHERE rule_id=$1", &[&id])
                        .await?;
                }
                tx.execute(
                    "INSERT INTO targets(rule_id,account_id) SELECT $1,unnest($2::uuid[])",
                    &[&id, &r.targets],
                )
                .await?;
            }
            Change::Order(ids) => {
                let total: i64 = tx
                    .query_one("SELECT count(*) FROM rules", &[])
                    .await?
                    .get(0);
                if ids.len() != total as usize
                    || ids.iter().collect::<HashSet<_>>().len() != ids.len()
                {
                    return invalid("全ルールの ID を重複なく指定してください");
                }
                let n = tx
                    .execute(
                        "UPDATE rules SET priority=t.pos FROM unnest($1::uuid[]) WITH \
                            ORDINALITY AS t(id,pos) WHERE rules.id=t.id",
                        &[ids],
                    )
                    .await?;
                if n != total as u64 {
                    return invalid("不明なルールです");
                }
            }
            Change::Apply => unreachable!(),
        }
        Ok(())
    }
}

impl crate::Service {
    // Called from a detached task: disconnecting HTTP clients cannot cancel a move.
    pub async fn change(
        &self,
        method: &str,
        path: &str,
        data: &[u8],
        version: i64,
    ) -> Result<Value> {
        let _guard = self.writer.lock().await;
        let mut db = self.pool.get().await?;
        self.recover(&mut db).await?;
        let actual: i64 = db
            .query_one("SELECT version FROM revision", &[])
            .await?
            .get(0);
        if actual != version {
            return Err(problem(
                412,
                "別の操作で更新されました。再読み込みしてください",
            ));
        }
        if method == "POST" && path.starts_with("tls/") {
            let row = db.query_one("SELECT hostname FROM server", &[]).await?;
            return self.tls_action(path, row.get(0), data, version).await;
        }
        let mut req = Request::new(method, path, data).await?;
        if matches!(req.change, Change::Apply) {
            self.control("apply", None).await?;
            return Ok(json!({"version":version}));
        }
        req.check(&db).await?;
        if let Some(op) = &req.movement {
            op.prepare(self, &db).await?;
        }
        let result = self.commit(&mut db, &mut req, version).await;
        if req.movement.is_some() {
            drop(db);
            let mut fresh = self.pool.get().await?;
            self.recover(&mut fresh).await?;
        }
        result
    }

    async fn commit(&self, db: &mut Client, req: &mut Request, version: i64) -> Result<Value> {
        let tx = db.transaction().await?;
        if req.movement.is_some() {
            ensure!(tx.execute("DELETE FROM movement", &[]).await? == 1);
        }
        ensure!(
            tx.execute(
                "UPDATE revision SET version=version+1 WHERE version=$1",
                &[&version]
            )
            .await?
                == 1
        );
        let mut reply = json!({"version":version+1});
        req.execute(&tx, &mut reply).await?;
        if let Some(op) = &req.movement {
            op.perform(self).await?;
        }
        tx.commit().await?;
        if req.create {
            reply["id"] = json!(req.id);
        }
        Ok(reply)
    }
}
