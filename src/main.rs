mod autoconfig;
mod dkim;
mod dns;
mod manage;
mod routing;
mod storage;
mod tls;

use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{any, get},
};
use deadpool_postgres::{Client, Manager, Pool, Runtime};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    net::IpAddr,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, UnixListener},
    process::Command,
    sync::{Mutex, RwLock, Semaphore},
};
use tokio_postgres::{NoTls, error::SqlState};

type App = Arc<Service>;
struct Service {
    pool: Pool,
    root: PathBuf,
    writer: Mutex<()>,
    routes: RwLock<routing::Routes>,
    dns_limit: Semaphore,
    standalone: bool,
    token: String,
}

#[derive(Debug)]
struct Problem(u16, &'static str);
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Problem {}
fn problem(code: u16, msg: &'static str) -> anyhow::Error {
    Problem(code, msg).into()
}
fn invalid<T>(msg: &'static str) -> Result<T> {
    Err(problem(400, msg))
}
fn conflict<T>(msg: &'static str) -> Result<T> {
    Err(problem(409, msg))
}

fn failure(err: anyhow::Error) -> Response {
    let (status, message) = if let Some(p) = err.downcast_ref::<Problem>() {
        (p.0, p.1)
    } else if let Some(e) = err.downcast_ref::<tokio_postgres::Error>() {
        match e.code() {
            Some(&SqlState::UNIQUE_VIOLATION) => (409, "同じデータが登録されています"),
            Some(&SqlState::FOREIGN_KEY_VIOLATION | &SqlState::RESTRICT_VIOLATION) => {
                (409, "配送ルールで使用中、または参照先が存在しません")
            }
            _ => {
                eprintln!(
                    "database error: {e}, SQLSTATE {:?}",
                    e.code().map(|c| c.code())
                );
                (503, "データベースエラー")
            }
        }
    } else {
        eprintln!("request: {err:#}");
        (
            503,
            "操作に失敗しました。最新の状態とサーバーログを確認してください",
        )
    };
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"error":message})),
    )
        .into_response()
}

async fn snapshot(db: &Client) -> Result<Value> {
    Ok(db.query_one(include_str!("state.sql"), &[]).await?.get(0))
}

async fn active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .await
        .is_ok_and(|s| s.success())
}

async fn dispatch(
    app: App,
    method: Method,
    path: String,
    headers: HeaderMap,
    data: Bytes,
) -> Result<Value> {
    match (method.as_str(), path.as_str()) {
        ("GET", "state") => {
            let mut data = snapshot(&app.pool.get().await?).await?;
            for domain in data["domains"].as_array_mut().unwrap() {
                let dns = &domain["dns"];
                if let Some(txt) = dns["dkim"].as_str().filter(|s| !s.is_empty()) {
                    domain["dkim_record"] = dkim::record(
                        domain["name"].as_str().unwrap(),
                        dns["selector"].as_str().unwrap_or_default(),
                        txt,
                    );
                }
            }
            Ok(data)
        }
        ("GET", "tls") => app.tls_status().await,
        ("GET", "status") => {
            let (postfix, dovecot) = tokio::join!(active("postfix"), active("dovecot"));
            let db = app.pool.get().await?;
            let healthy = db.query_opt("SELECT 1 FROM movement", &[]).await?.is_none()
                && !FsPath::new("/run/mycarrier-resume").exists();
            Ok(
                json!({"postfix":postfix,"dovecot":dovecot,"postgresql":true,"storage":healthy,"standalone":app.standalone}),
            )
        }
        ("GET", _) if path.starts_with("domains/") && path.ends_with("/dns") => {
            let id = path
                .split('/')
                .nth(1)
                .unwrap()
                .parse()
                .map_err(|_| problem(400, "UUID が不正です"))?;
            if path != format!("domains/{id}/dns") {
                return invalid("URL が不正です");
            }
            app.dns(id).await
        }
        ("GET", _) if path.starts_with("trash/") => {
            let parts: Vec<_> = path.split('/').collect();
            let ["trash", id, "messages", offset] = parts.as_slice() else {
                return invalid("URL が不正です");
            };
            let id = id.parse().map_err(|_| problem(400, "UUID が不正です"))?;
            let offset = offset
                .parse()
                .map_err(|_| problem(400, "開始位置が不正です"))?;
            tokio::spawn(async move { app.browse(id, offset).await }).await?
        }
        ("POST", "test") => {
            #[derive(serde::Deserialize)]
            struct Test {
                address: String,
            }
            let addr = routing::address(&manage::parse::<Test>(&data)?.address)?;
            Ok(json!({"address":addr,"match":app.route(&addr).await?}))
        }
        ("POST" | "PUT" | "DELETE", _) => {
            let version = headers
                .get(header::IF_MATCH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix('"')?.strip_suffix('"')?.parse().ok())
                .ok_or_else(|| problem(428, "If-Match に現在のバージョンが必要です"))?;
            tokio::spawn(async move { app.change(method.as_str(), &path, &data, version).await })
                .await?
        }
        _ => Err(problem(404, "操作が存在しません")),
    }
}

async fn api(
    State(app): State<App>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    data: Bytes,
) -> Response {
    match dispatch(app, method, path, headers, data).await {
        Ok(v) => {
            let version = v["version"].as_i64();
            let mut response = Json(v).into_response();
            if let Some(n) = version {
                response
                    .headers_mut()
                    .insert(header::ETAG, format!("\"{n}\"").parse().unwrap());
            }
            response
        }
        Err(e) => failure(e),
    }
}

async fn secure(State(app): State<App>, req: axum::extract::Request, next: Next) -> Response {
    if req.uri().path().starts_with("/api/") {
        let value = req
            .headers()
            .get(header::AUTHORIZATION)
            .map(|h| h.as_bytes())
            .unwrap_or_default();
        if !bool::from(value.ct_eq(app.token.as_bytes())) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"管理トークンを確認してください"})),
            )
                .into_response();
        }
    }
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
}

fn socket(path: &FsPath) -> Result<UnixListener> {
    if path.try_exists()? {
        ensure!(
            path.symlink_metadata()?.file_type().is_socket(),
            "expected a socket"
        );
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

fn setting(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.into())
}

async fn init(db: &mut Client, args: &[String]) -> Result<()> {
    ensure!(args.len() >= 4, "mycarrier init <hostname> <ip> [ip ...]");
    let host = routing::hostname(&args[2])?;
    ensure!(host != routing::INTERNAL);
    let mut ips = args[3..]
        .iter()
        .map(|i| i.parse::<IpAddr>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ips.sort();
    ips.dedup();
    ensure!(ips.len() <= 16);
    let tx = db.transaction().await?;
    tx.batch_execute(include_str!("schema.sql")).await?;
    tx.execute(
        "INSERT INTO server(hostname,ips) VALUES ($1,$2)",
        &[&host, &json!(ips)],
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    if args.len() == 3 && args[1] == "preview" {
        return storage::preview(args[2].parse()?);
    }
    let cfg: tokio_postgres::Config = setting(
        "DATABASE_URL",
        "host=/var/run/postgresql dbname=mycarrier user=mycarrier",
    )
    .parse()?;
    let pool = Pool::builder(Manager::new(cfg, NoTls))
        .max_size(16)
        .runtime(Runtime::Tokio1)
        .wait_timeout(Some(Duration::from_secs(5)))
        .build()?;
    if args.get(1).is_some_and(|s| s == "init") {
        return init(&mut pool.get().await?, &args).await;
    }
    if args.get(1).is_some_and(|s| s == "export-dkim") {
        ensure!(
            args.len() == 5,
            "mycarrier export-dkim DOMAIN SELECTOR OUTPUT"
        );
        return dkim::export(&pool.get().await?, &args[2], &args[3], &args[4]).await;
    }
    let standalone = args.get(1).is_some_and(|s| s == "--standalone");
    ensure!(
        args.len() == 1 || standalone,
        "usage: mycarrier [init HOST IP... | --standalone]"
    );
    let root = PathBuf::from(setting("MC_ROOT", "/var/lib/mycarrier"));
    let lock = File::open(&root)?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .context("mail store already locked")?;
    let live = root.join("live").metadata()?;
    let trash = root.join("trash").metadata()?;
    ensure!(
        live.is_dir() && trash.is_dir() && live.dev() == trash.dev() && live.ino() != trash.ino(),
        "invalid live/trash directories"
    );
    let secret = fs::read_to_string(setting("MC_TOKEN_FILE", "/etc/mycarrier/token"))?;
    ensure!(secret.trim().len() >= 32, "admin token too short");
    let app = Arc::new(Service {
        pool,
        root,
        writer: Mutex::new(()),
        routes: RwLock::default(),
        dns_limit: Semaphore::new(3),
        standalone,
        token: format!("Bearer {}", secret.trim()),
    });
    app.pool
        .get()
        .await?
        .batch_execute(include_str!("schema.sql"))
        .await?;
    app.pool
        .get()
        .await?
        .query_one("SELECT hostname FROM server", &[])
        .await
        .context("run init first")?;
    app.maintain().await?;
    let admin = socket(FsPath::new(&setting(
        "MC_API_SOCKET",
        "/run/mycarrier/api.sock",
    )))?;
    let maps = socket(FsPath::new(&setting(
        "MC_MAP_SOCKET",
        "/run/mycarrier-map/lookup.sock",
    )))?;
    let tcp = TcpListener::bind(("127.0.0.1", setting("MC_PORT", "8787").parse::<u16>()?)).await?;
    let api = Router::new()
        .route("/api/{*path}", any(api))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(app.clone());
    let web = api
        .clone()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/app.css"),
                )
            }),
        )
        .layer(middleware::from_fn_with_state(app.clone(), secure));
    let public = env::var_os("MC_AUTOCONFIG_SOCKET")
        .map(|path| socket(FsPath::new(&path)))
        .transpose()?;
    let discovery = autoconfig::router(app.pool.clone());
    let maintenance = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Err(e) = maintenance.maintain().await {
                eprintln!("maintenance: {e:#}");
            }
        }
    });
    tokio::select! {
        r=async move {
            match public {
                Some(listener) => axum::serve(listener, discovery).await,
                None => std::future::pending().await,
            }
        }=>r?,
        r=axum::serve(admin,api)=>r?,
        r=axum::serve(tcp,web)=>r?,
        r=routing::serve(maps,app)=>r?,
    }
    Ok(())
}
