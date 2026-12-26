use crate::{invalid, problem};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::IpAddr, time::Duration};
use tokio::{process::Command, task::JoinSet, time::timeout};
use uuid::Uuid;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub selector: String,
    pub dkim: String,
    spf: String,
    dmarc: String,
    sts_id: String,
    tlsrpt: String,
}

impl Policy {
    pub fn validate(&self, domain: &str) -> Result<()> {
        let valid = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
        if self.selector.len() > 63
            || !self.selector.bytes().all(valid)
            || self.selector.starts_with('-')
            || self.selector.ends_with('-')
            || self.sts_id.len() > 32
            || !self.sts_id.bytes().all(|b| b.is_ascii_alphanumeric())
            || domain.len() + 13 + self.selector.len().max(7) > 253
        {
            return invalid("セレクター、ドメインの長さ、または MTA-STS ID が不正です");
        }
        for (v, prefix) in [
            (&self.spf, "v=spf1 "),
            (&self.dmarc, "v=DMARC1;"),
            (&self.dkim, "v=DKIM1;"),
            (&self.tlsrpt, "v=TLSRPTv1;"),
        ] {
            if !v.is_empty()
                && (v.len() > 4096
                    || !v.starts_with(prefix)
                    || !v.bytes().all(|b| (32..127).contains(&b)))
            {
                return invalid("TXT レコードのバージョンまたは内容を確認してください");
            }
        }
        if !self.dkim.is_empty() && !valid_key(&self.dkim) {
            return invalid("DKIM 公開鍵を確認してください");
        }
        Ok(())
    }

    fn records(self, domain: &str, host: &str, ips: &[IpAddr]) -> Vec<Record> {
        let mut records = vec![Record::new("MX", domain, format!("10 {host}."))];
        records.push(Record::new(
            "Autoconfig",
            &format!("autoconfig.{domain}"),
            format!("{host}."),
        ));
        for family in ["A", "AAAA"] {
            let expected = ips
                .iter()
                .filter(|i| i.is_ipv4() == (family == "A"))
                .map(ToString::to_string)
                .collect();
            records.push(Record {
                label: family,
                name: host.to_owned(),
                expected,
            });
        }
        for ip in ips {
            records.push(Record::new("PTR", &ip.to_string(), format!("{host}.")));
        }
        let default = |s: String, fallback: String| if s.is_empty() { fallback } else { s };
        let selector = default(self.selector, "default".into());
        records.extend([
            Record::new("SPF", domain, default(self.spf, "v=spf1 mx -all".into())),
            Record::new(
                "DKIM",
                &format!("{selector}._domainkey.{domain}"),
                default(self.dkim, "v=DKIM1; k=rsa; p=<公開鍵>".into()),
            ),
            Record::new(
                "DMARC",
                &format!("_dmarc.{domain}"),
                default(self.dmarc, "v=DMARC1; p=none".into()),
            ),
            Record::new(
                "MTA-STS",
                &format!("_mta-sts.{domain}"),
                format!("v=STSv1; id={}", default(self.sts_id, "1".into())),
            ),
            Record::new(
                "TLS-RPT",
                &format!("_smtp._tls.{domain}"),
                default(
                    self.tlsrpt,
                    format!("v=TLSRPTv1; rua=mailto:tlsrpt@{domain}"),
                ),
            ),
        ]);
        records
    }
}

fn valid_key(txt: &str) -> bool {
    txt.split(';')
        .map(str::trim)
        .find_map(|v| v.strip_prefix("p="))
        .and_then(|v| STANDARD.decode(v).ok())
        .is_some_and(|v| v.len() >= 32)
}

#[derive(Serialize)]
struct Record {
    label: &'static str,
    name: String,
    expected: Vec<String>,
}
impl Record {
    fn new(label: &'static str, name: &str, value: String) -> Self {
        Self {
            label,
            name: name.into(),
            expected: vec![value],
        }
    }
    fn kind(&self) -> &str {
        match self.label {
            "MX" | "PTR" | "A" | "AAAA" => self.label,
            "Autoconfig" => "CNAME",
            _ => "TXT",
        }
    }
    async fn lookup(&self) -> Result<Vec<String>> {
        let mut cmd = Command::new("/usr/bin/dig");
        cmd.kill_on_drop(true).args([
            "-r",
            "+time=3",
            "+tries=1",
            "+noall",
            "+comments",
            "+answer",
        ]);
        if self.label == "PTR" {
            cmd.args(["-x", &self.name]);
        } else {
            cmd.args(["-q", &format!("{}.", self.name), "-t", self.kind()]);
        }
        let output = timeout(Duration::from_secs(6), cmd.output()).await??;
        ensure!(output.status.success());
        self.parse(&String::from_utf8(output.stdout)?)
    }
    fn parse(&self, output: &str) -> Result<Vec<String>> {
        ensure!(output.contains("status: NOERROR,") || output.contains("status: NXDOMAIN,"));
        let mut result = Vec::new();
        for line in output.lines().filter(|l| !l.starts_with(';')) {
            let mut columns = line.split_ascii_whitespace();
            if columns.nth(3) != Some(self.kind()) {
                continue;
            }
            let text = columns.collect::<Vec<_>>().join(" ");
            if self.kind() == "TXT" {
                let txt = text.trim_matches('"').replace("\" \"", "");
                if self.label == "SPF" && !txt.to_ascii_lowercase().starts_with("v=spf1") {
                    continue;
                }
                result.push(txt)
            } else {
                result.push(text.to_ascii_lowercase())
            }
        }
        Ok(result)
    }
    fn compare(&self, actual: &[String]) -> &str {
        if self.expected.is_empty() {
            return if actual.is_empty() {
                "optional"
            } else {
                "mismatch"
            };
        }
        if actual.is_empty() {
            return "missing";
        }
        if self.label == "DKIM" && self.expected[0].contains('<') {
            return if actual.len() == 1 && valid_key(&actual[0]) {
                "unverified"
            } else {
                "mismatch"
            };
        }
        if self.expected.len() == actual.len() && self.expected.iter().all(|e| actual.contains(e)) {
            "ok"
        } else {
            "mismatch"
        }
    }
}

impl crate::Service {
    pub async fn dns(&self, id: Uuid) -> Result<Value> {
        let _permit = self
            .dns_limit
            .try_acquire()
            .map_err(|_| problem(429, "他の DNS 検査が完了するまでお待ちください"))?;
        let r = self
            .pool
            .get()
            .await?
            .query_opt(
                "SELECT name,dns,hostname,ips FROM domains CROSS JOIN server WHERE id=$1",
                &[&id],
            )
            .await?
            .ok_or_else(|| problem(404, "ドメインが存在しません"))?;
        let policy: Policy = serde_json::from_value(r.get(1))?;
        let ips: Vec<IpAddr> = serde_json::from_value(r.get(3))?;
        let mut jobs = JoinSet::new();
        for (i, rec) in policy
            .records(r.get(0), r.get(2), &ips)
            .into_iter()
            .enumerate()
        {
            jobs.spawn(async move {
                let (actual,status)=match rec.lookup().await {
                    Ok(records)=>(json!(records),rec.compare(&records).to_owned()),
                    Err(_)=>(Value::Null,"error".to_owned())
                };
                (i,json!({"label":rec.label,"name":rec.name,"type":rec.kind(),"expected":rec.expected,"actual":actual,"status":status}))
            });
        }
        let mut out = Vec::new();
        while let Some(job) = jobs.join_next().await {
            out.push(job?);
        }
        out.sort_by_key(|v| v.0);
        Ok(json!(out.into_iter().map(|v| v.1).collect::<Vec<_>>()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_delegated_reverse_and_txt_chunks() {
        let rec = Record::new("PTR", "192.0.2.4", "mail.example.org.".into());
        let values = rec
            .parse(";; status: NOERROR,\na 1 IN CNAME b\nb 1 IN PTR MAIL.EXAMPLE.org.")
            .unwrap();
        assert_eq!(rec.compare(&values), "ok");
        let rec = Record::new("SPF", "example.org", "v=spf1 mx -all".into());
        let values = rec
            .parse(";; status: NOERROR,\na 1 IN TXT \"other\"\na 1 IN TXT \"v=spf1 \" \"mx -all\"")
            .unwrap();
        assert_eq!(rec.compare(&values), "ok");
        assert_eq!(rec.compare(&[]), "missing");
        assert_eq!(
            rec.compare(&[values[0].clone(), values[0].clone()]),
            "mismatch"
        );
        assert!(rec.parse(";; status: SERVFAIL,").is_err());
    }
}
