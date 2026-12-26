//! Narrow interface to the root-owned Certbot job. The caller controls neither
//! the hostname nor paths, Certbot options, hook commands or the directory URL.
use crate::{Service, conflict, invalid, manage::parse, problem, routing::address};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    email: String,
    challenge: String,
    mode: String,
    agree: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    job: Uuid,
}

fn request(path: &str, host: &str, body: &[u8]) -> Result<(&'static str, String)> {
    match path {
        "tls/start" => {
            let start: Start = parse(body)?;
            if !start.agree {
                return invalid("Let's Encrypt の利用規約に同意してください");
            }
            if !matches!(start.challenge.as_str(), "http" | "dns")
                || !matches!(start.mode.as_str(), "test" | "issue")
            {
                return invalid("認証方式または申請種別が不正です");
            }
            let email = address(&start.email)?;
            Ok((
                "start",
                format!("{host} {} {} {email}\n", start.mode, start.challenge),
            ))
        }
        "tls/confirm" | "tls/cancel" => {
            let input: Job = parse(body)?;
            Ok((
                if path == "tls/confirm" {
                    "confirm"
                } else {
                    "cancel"
                },
                format!("{}\n", input.job),
            ))
        }
        _ => Err(problem(404, "操作が存在しません")),
    }
}

async fn control(action: &str, input: &str) -> Result<String> {
    let mut child = Command::new("/usr/bin/sudo")
        .args(["-n", "/usr/local/libexec/mycarrier-acme", action])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(input.as_bytes()).await?;
    }
    let out = timeout(Duration::from_secs(20), child.wait_with_output()).await??;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8(out.stdout)?),
        Some(40) => {
            conflict("認証が進行中、または指定した認証は終了しました。状態を更新してください")
        }
        Some(41) => conflict("ホスト名または申請内容がサーバー設定と一致しません"),
        Some(42) => Err(problem(503, "Certbot がインストールされていません")),
        Some(43) => conflict("メール設定ファイルが変更されています。整合性を確認してください"),
        Some(44) => conflict("指定の TXT をまだ確認できません。DNS 反映後に再度お試しください"),
        _ => Err(problem(503, "証明書管理サービスを確認してください")),
    }
}

fn status(output: &str) -> Result<Value> {
    let fields: HashMap<_, _> = output.lines().filter_map(|s| s.split_once('=')).collect();
    let phase = fields
        .get("phase")
        .ok_or_else(|| problem(503, "証明書の状態を取得できません"))?;
    let host = fields
        .get("host")
        .ok_or_else(|| problem(503, "ホスト名を取得できません"))?;
    let enabled = |k: &str| fields.get(k) == Some(&"yes");
    let challenge = fields
        .get("txt")
        .map(|value| json!({"name":format!("_acme-challenge.{host}"),"value":value}));
    Ok(json!({
        "hostname":host,"phase":phase,"ready":enabled("ready"),"mode":fields.get("mode"),
        "job":fields.get("job"),"challenge":fields.get("challenge"),"dns":challenge,
        "certificate":{"issuer":fields.get("issuer"),"expires_at":fields.get("notAfter"),
            "trusted":enabled("trusted"),"expiring":enabled("expiring"),"method":fields.get("method"),
            "auto_renew":enabled("timer") && fields.get("method")==Some(&"http")}
    }))
}

impl Service {
    pub async fn tls_status(&self) -> Result<Value> {
        if self.standalone {
            return Ok(json!({"ready":false,"phase":"disabled"}));
        }
        status(&control("status", "").await?)
    }

    pub async fn tls_action(
        &self,
        path: &str,
        host: &str,
        body: &[u8],
        version: i64,
    ) -> Result<Value> {
        let (op, input) = request(path, host, body)?;
        if self.standalone {
            return Err(problem(503, "テスト環境では証明書を取得できません"));
        }
        control(op, &input).await?;
        Ok(json!({"version":version,"tls":self.tls_status().await?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_requests() {
        let test = |s: &str| request("tls/start", "mx.example.org", s.as_bytes());
        let valid = r#"{"email":"ops@example.org","challenge":"http","mode":"test","agree":true}"#;
        assert_eq!(
            test(valid).unwrap().1,
            "mx.example.org test http ops@example.org\n"
        );
        for bad in [
            valid.replace("true", "false"),
            valid.replace("http", "--help"),
            valid.replace("ops", r"ops\n"),
            valid.replace("test", "prod"),
            valid.replace("{", r#"{"host":"other.org","#),
        ] {
            assert!(test(&bad).is_err());
        }
        assert!(request("tls/cancel", "", br#"{"job":"unknown"}"#).is_err());
    }
    #[test]
    fn only_exposes_selected_status_fields() {
        let v=status("host=mx.example.org\nphase=dns_wait\nissuer=CN=Test\ntxt=record\nsecret=password\nmethod=dns\ntimer=yes").unwrap();
        assert_eq!(v["certificate"]["issuer"], "CN=Test");
        assert_eq!(v["dns"]["name"], "_acme-challenge.mx.example.org");
        assert_eq!(v["certificate"]["auto_renew"], false);
        assert!(!v.to_string().contains("password"));
    }
}
