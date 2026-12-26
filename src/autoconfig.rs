//! Public Thunderbird endpoint. Never mount the administrative router here.
use crate::routing::hostname;
use axum::{
    Router,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode, header, uri::Authority},
    response::{IntoResponse, Response},
    routing::get,
};
use deadpool_postgres::Pool;

const CONFIG: &str = "/mail/config-v1.1.xml";
const WELL_KNOWN: &str = "/.well-known/autoconfig/mail/config-v1.1.xml";

pub fn router(pool: Pool) -> Router {
    Router::new()
        .route(CONFIG, get(config))
        .route(WELL_KNOWN, get(config))
        .with_state(pool)
}

fn domain(host: &str, path: &str) -> Option<String> {
    let authority = host.parse::<Authority>().ok()?;
    if host.contains('@') || (host.contains(':') && authority.port_u16().is_none()) {
        return None;
    }
    let name = hostname(
        authority
            .host()
            .strip_suffix('.')
            .unwrap_or(authority.host()),
    )
    .ok()?;
    match path {
        CONFIG => hostname(name.strip_prefix("autoconfig.")?).ok(),
        WELL_KNOWN => Some(name),
        _ => None,
    }
}

async fn config(
    State(pool): State<Pool>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    // Ignore emailaddress entirely. Aliases can deliver to several unrelated logins.
    let name = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| domain(h, uri.path()))
        .ok_or(StatusCode::NOT_FOUND)?;
    let row = pool
        .get()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .query_opt(
            "SELECT hostname FROM server CROSS JOIN domains WHERE name=$1",
            &[&name],
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    // Both interpolated strings are validated ASCII DNS names.
    let server = hostname(row.get(0)).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<clientConfig version="1.1">
  <emailProvider id="{name}">
    <domain>{name}</domain>
    <displayName>{name}</displayName>
    <displayShortName>{name}</displayShortName>
    <incomingServer type="imap">
      <hostname>{server}</hostname>
      <port>993</port>
      <socketType>SSL</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILADDRESS%</username>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>{server}</hostname>
      <port>587</port>
      <socketType>STARTTLS</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILADDRESS%</username>
    </outgoingServer>
  </emailProvider>
</clientConfig>
"#
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        xml,
    )
        .into_response())
}
