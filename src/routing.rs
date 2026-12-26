use crate::{App, invalid};
use anyhow::{Result, ensure};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    time::timeout,
};
use uuid::Uuid;

pub const INTERNAL: &str = "mailbox.invalid";

pub fn hostname(input: &str) -> Result<String> {
    let name = input.to_ascii_lowercase();
    if name.len() > 253
        || !name.contains('.')
        || name.parse::<std::net::IpAddr>().is_ok()
        || !name.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return invalid("ドメイン名を確認してください（国際化ドメイン名は Punycode）");
    }
    Ok(name)
}

pub fn address(input: &str) -> Result<String> {
    let (local, domain) = input.split_once('@').unwrap_or_default();
    if input.len() > 254
        || local.len() > 64
        || local.split('.').any(str::is_empty)
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        || domain.eq_ignore_ascii_case(INTERNAL)
    {
        return invalid("メールアドレスを確認してください");
    }
    Ok(format!(
        "{}@{}",
        local.to_ascii_lowercase(),
        hostname(domain)?
    ))
}

fn compile(pattern: &str) -> Result<Regex> {
    // Reject unbalanced groups before embedding the expression in a wrapper.
    RegexBuilder::new(pattern)
        .size_limit(512 * 1024)
        .build()
        .map_err(|_| crate::problem(400, "正規表現が不正、または複雑すぎます"))?;
    // Scope flags to the expression and always match the whole address.
    RegexBuilder::new(&format!(r"\A(?:{pattern})\z"))
        .size_limit(512 * 1024)
        .dfa_size_limit(512 * 1024)
        .build()
        .map_err(|_| crate::problem(400, "正規表現が不正、または複雑すぎます"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleInput {
    pub domain_id: Uuid,
    pub kind: String,
    pub pattern: String,
    pub targets: Vec<Uuid>,
}

impl RuleInput {
    pub fn validate(&mut self, domain: &str) -> Result<()> {
        if self.targets.is_empty()
            || self.targets.len() > 50
            || self.targets.iter().collect::<HashSet<_>>().len() != self.targets.len()
        {
            return invalid("重複のない配送先を1〜50件指定してください");
        }
        match self.kind.as_str() {
            "exact" => {
                self.pattern = address(&self.pattern)?;
                if !self.pattern.ends_with(&format!("@{domain}")) {
                    return invalid("ルールのドメインが一致しません");
                }
            }
            "regex" if (1..=512).contains(&self.pattern.len()) => {
                compile(&self.pattern)?;
            }
            _ => return invalid("種別またはパターンの長さが不正です"),
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Rule {
    id: Uuid,
    domain_id: Uuid,
    kind: String,
    pattern: String,
    targets: Vec<Uuid>,
    #[serde(skip)]
    regex: Option<Regex>,
}
#[derive(Serialize, Debug, PartialEq)]
pub struct Delivery {
    rule_id: Uuid,
    targets: Vec<Uuid>,
}

#[derive(Default)]
pub struct Routes {
    version: i64,
    domains: HashMap<String, Uuid>,
    rules: Vec<Rule>,
}

impl Routes {
    fn lookup(&self, addr: &str) -> Option<Delivery> {
        let domain = self.domains.get(addr.split_once('@')?.1)?;
        self.rules
            .iter()
            .find(|r| {
                &r.domain_id == domain
                    && match &r.regex {
                        Some(re) => re.is_match(addr),
                        None => r.pattern == addr,
                    }
            })
            .map(|r| Delivery {
                rule_id: r.id,
                targets: r.targets.clone(),
            })
    }
}

impl crate::Service {
    pub async fn route(&self, addr: &str) -> Result<Option<Delivery>> {
        let db = self.pool.get().await?;
        let version: i64 = db
            .query_one("SELECT version FROM revision", &[])
            .await?
            .get(0);
        {
            let current = self.routes.read().await;
            if current.version >= version {
                return Ok(current.lookup(addr));
            }
        }
        let mut current = self.routes.write().await;
        if current.version < version {
            let data = crate::snapshot(&db).await?;
            let mut rules: Vec<Rule> = serde_json::from_value(data["rules"].clone())?;
            for r in &mut rules {
                ensure!(!r.targets.is_empty());
                if r.kind == "regex" {
                    r.regex = Some(compile(&r.pattern)?);
                }
            }
            let mut domains = HashMap::new();
            for d in data["domains"].as_array().unwrap() {
                domains.insert(
                    d["name"].as_str().unwrap().to_owned(),
                    serde_json::from_value(d["id"].clone())?,
                );
            }
            *current = Routes {
                version: data["version"].as_i64().unwrap(),
                domains,
                rules,
            };
        }
        Ok(current.lookup(addr))
    }

    async fn answer(&self, query: &str) -> Result<String> {
        let (map, key) = query.split_once(' ').unwrap_or_default();
        match map {
            "domains" => {
                if self
                    .pool
                    .get()
                    .await?
                    .query_opt(
                        "SELECT 1 FROM domains WHERE name=$1",
                        &[&key.to_ascii_lowercase()],
                    )
                    .await?
                    .is_some()
                {
                    return Ok("OK 1".into());
                }
            }
            "aliases" => {
                if let Ok(addr) = address(key)
                    && let Some(delivery) = self.route(&addr).await?
                {
                    let recipients = delivery
                        .targets
                        .iter()
                        .map(|id| format!("{id}@{INTERNAL}"))
                        .collect::<Vec<_>>()
                        .join(",");
                    return Ok(format!("OK {recipients}"));
                }
            }
            _ => return Ok("PERM unknown map".into()),
        }
        Ok("NOTFOUND ".into())
    }
}

async fn exchange(stream: &mut UnixStream, app: &App) -> Result<()> {
    let mut len = 0;
    loop {
        let c = stream.read_u8().await?;
        if c == b':' {
            break;
        }
        ensure!(c.is_ascii_digit());
        len = len * 10 + (c - b'0') as usize;
        ensure!(len <= 4096);
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await?;
    ensure!(stream.read_u8().await? == b',');
    let reply = match std::str::from_utf8(&buf) {
        Ok(q) => app.answer(q).await.unwrap_or_else(|err| {
            eprintln!("socketmap: {err:#}");
            "TEMP database unavailable".into()
        }),
        Err(_) => "NOTFOUND ".into(),
    };
    stream
        .write_all(format!("{}:{reply},", reply.len()).as_bytes())
        .await?;
    Ok(())
}

pub async fn serve(socket: UnixListener, app: App) -> Result<()> {
    loop {
        let (mut stream, _) = socket.accept().await?;
        let app = app.clone();
        tokio::spawn(async move {
            while let Ok(Ok(())) =
                timeout(Duration::from_secs(120), exchange(&mut stream, &app)).await
            {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_and_reserved() {
        assert_eq!(address("X.Y+Z@Example.Org").unwrap(), "x.y+z@example.org");
        for bad in [
            "a@MAILBOX.invalid",
            "@example.org",
            "u@a.b\n",
            "../@x.t",
            "a..b@x.y",
            "a@-a.org",
            "x@y@z.t",
        ] {
            assert!(address(bad).is_err());
        }
    }
    #[test]
    fn first_wins_with_domain_scope() {
        let id = Uuid::new_v4();
        let mut routes = Routes::default();
        routes.domains.insert("a.org".into(), id);
        routes.domains.insert("b.org".into(), Uuid::new_v4());
        for pattern in [r"sales.*@.*", r".*"] {
            routes.rules.push(Rule {
                id: Uuid::new_v4(),
                domain_id: id,
                kind: "regex".into(),
                pattern: pattern.into(),
                regex: Some(compile(pattern).unwrap()),
                targets: vec![id],
            });
        }
        assert_eq!(
            routes.lookup("sales@a.org").unwrap().rule_id,
            routes.rules[0].id
        );
        assert_eq!(
            routes.lookup("xsales@a.org").unwrap().rule_id,
            routes.rules[1].id
        );
        assert!(routes.lookup("sales@b.org").is_none());
        assert!(compile("(").is_err());
        assert!(compile("x)|(?:y").is_err());
    }
}
