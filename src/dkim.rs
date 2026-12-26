//! DKIM key provisioning. Only the public TXT value crosses the HTTP boundary.
use crate::{conflict, dns::Policy, invalid, problem};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use deadpool_postgres::{Client, Transaction};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt, process::Stdio, time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generate {
    pub selector: String,
}

// Group quoted strings as a single TXT RR. Keep the public value in the DB
// unquoted, so DNS checks can compare it after joining the resolver's chunks.
pub fn record(domain: &str, selector: &str, txt: &str) -> Value {
    let selector = if selector.is_empty() {
        "default"
    } else {
        selector
    };
    let parts: Vec<_> = txt
        .as_bytes()
        .chunks(200)
        .map(|part| std::str::from_utf8(part).expect("validated ASCII TXT"))
        .collect();
    let multiline = parts
        .iter()
        .map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join("\n");
    json!({"name":format!("{selector}._domainkey.{domain}"), "parts":parts, "multiline":multiline})
}

pub fn normalize(value: &str) -> Result<String> {
    let value = value.trim();
    if !value.starts_with('"') {
        return Ok(value.to_owned());
    }
    let mut rest = value;
    let mut out = String::new();
    while !rest.is_empty() {
        let Some((part, next)) = rest.strip_prefix('"').and_then(|s| s.split_once('"')) else {
            return invalid("DKIM TXT の引用符を確認してください");
        };
        if part.len() > 255 {
            return invalid("DKIM TXT の各部分は255文字以内にしてください");
        }
        out.push_str(part);
        rest = next.trim_start();
    }
    Ok(out)
}

async fn generate_pair() -> Result<(Vec<u8>, String)> {
    // Pass the PEM directly through a pipe, never via argv, a log or a temporary file.
    let key = Command::new("/usr/bin/openssl")
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
        ])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(
        key.status.success() && key.stdout.starts_with(b"-----BEGIN PRIVATE KEY-----"),
        "DKIM key generation failed"
    );
    let mut child = Command::new("/usr/bin/openssl")
        .args(["pkey", "-pubout", "-outform", "DER"])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().context("OpenSSL stdin")?;
    input.write_all(&key.stdout).await?;
    drop(input);
    let public = child.wait_with_output().await?;
    ensure!(
        public.status.success() && !public.stdout.is_empty(),
        "DKIM public key generation failed"
    );
    let txt = format!(
        "v=DKIM1; h=sha256; k=rsa; p={}",
        STANDARD.encode(public.stdout)
    );
    Ok((key.stdout, txt))
}

pub async fn create(tx: &Transaction<'_>, id: Uuid, request: &Generate) -> Result<Value> {
    let row = tx
        .query_opt(
            "SELECT name,dns FROM domains WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await?
        .ok_or_else(|| problem(404, "ドメインが存在しません"))?;
    let name: &str = row.get(0);
    let mut policy: Policy = serde_json::from_value(row.get(1))?;
    if !policy.dkim.is_empty() {
        return conflict("既存の DKIM 公開鍵は上書きできません");
    }
    if request.selector.is_empty() {
        return invalid("セレクターを指定してください");
    }
    policy.selector = request.selector.to_ascii_lowercase();
    policy.validate(name)?;
    let (pem, txt) = timeout(Duration::from_secs(30), generate_pair()).await??;
    policy.dkim = txt;
    policy.validate(name)?;
    tx.execute(
        "INSERT INTO dkim_keys(domain_id,private_pem) VALUES ($1,$2)",
        &[&id, &pem],
    )
    .await?;
    tx.execute(
        "UPDATE domains SET dns=$2 WHERE id=$1",
        &[&id, &json!(policy)],
    )
    .await?;
    Ok(record(name, &policy.selector, &policy.dkim))
}

pub async fn delete(tx: &Transaction<'_>, id: Uuid) -> Result<()> {
    if tx
        .execute("DELETE FROM dkim_keys WHERE domain_id=$1", &[&id])
        .await?
        == 0
    {
        return Err(problem(404, "Mycarrier で作成した鍵がありません"));
    }
    tx.execute(
        r#"UPDATE domains SET dns=dns || '{"dkim":"","selector":""}'::jsonb WHERE id=$1"#,
        &[&id],
    )
    .await?;
    Ok(())
}

// Ordinary domain edits must neither erase a generated public key nor
// accidentally associate its private key with an unrelated TXT record.
pub async fn preserve(tx: &Transaction<'_>, id: Uuid, name: &str, dns: &mut Value) -> Result<()> {
    if let Some(row) = tx
        .query_opt(
            "SELECT dns FROM domains JOIN dkim_keys ON domain_id=id WHERE id=$1",
            &[&id],
        )
        .await?
    {
        let old: Value = row.get(0);
        for key in ["selector", "dkim"] {
            if dns[key] != "" && dns[key] != old[key] {
                return conflict("作成済みの DKIM 鍵とセレクターは DKIM 画面で管理してください");
            }
            dns[key] = old[key].clone();
        }
        serde_json::from_value::<Policy>(dns.clone())?.validate(name)?;
    }
    Ok(())
}

// Restricted to a local database principal with access to dkim_keys. No API route.
pub async fn export(db: &Client, domain: &str, selector: &str, path: &str) -> Result<()> {
    let row = db
        .query_opt(
            "SELECT private_pem FROM dkim_keys JOIN domains ON id=domain_id
        WHERE name=lower($1) AND dns->>'selector'=lower($2)",
            &[&domain, &selector],
        )
        .await?
        .context("no managed DKIM key for this domain and selector")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(row.get::<_, &[u8]>(0))?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_txt_round_trip() {
        for len in [199, 200, 201, 400, 420] {
            let txt = "a".repeat(len);
            let rec = record("example.org", "s1", &txt);
            let formatted = rec["multiline"].as_str().unwrap();
            assert_eq!(formatted.lines().count(), len.div_ceil(200));
            assert!(
                formatted
                    .lines()
                    .all(|l| l.len() <= 202 && l.starts_with('"') && l.ends_with('"'))
            );
            assert_eq!(normalize(formatted).unwrap(), txt);
        }
        assert_eq!(normalize(" \"ab\"\n  \"cd\" \"ef\"").unwrap(), "abcdef");
        assert!(normalize("\"abc\" extra").is_err());
        assert!(normalize("\"abc").is_err());
    }
}
