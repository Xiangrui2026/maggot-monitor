use super::*;
use axum::{Json, extract::Path, http::header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};
use tokio::net::lookup_host;

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    Http { url: String },
    Tcp { address: String },
    Database,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Input {
    pub name: String,
    #[serde(flatten)]
    pub probe: Probe,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    #[serde(flatten)]
    pub input: Input,
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
                && v.octets() != [168, 63, 129, 16]
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            a & 0xe000 == 0x2000
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff) | (0x2001, 0xdb8) | (0x2002, _) | (0x3fff, _)
                )
        }
    }
}
fn trusted(host: &str, port: u16) -> bool {
    matches!(
        (host, port),
        ("maggot-iam-web", 3000) | ("maggot-native", 8080)
    )
}
fn split_target(v: &str) -> Option<(&str, u16)> {
    let (host, p) = v.rsplit_once(':')?;
    let host = host.trim_matches(['[', ']']);
    let port = p.parse().ok()?;
    (!host.is_empty() && port != 0 && !host.contains(['/', '@', '?', '#', ' ']))
        .then_some((host, port))
}
impl Probe {
    pub fn target(&self) -> Option<(String, u16)> {
        match self {
            Self::Database => None,
            Self::Tcp { address } => {
                let (h, p) = split_target(address)?;
                Some((h.to_owned(), p))
            }
            Self::Http { url } => {
                let u = reqwest::Url::parse(url).ok()?;
                if !matches!(u.scheme(), "http" | "https")
                    || !u.username().is_empty()
                    || u.password().is_some()
                    || u.fragment().is_some()
                {
                    return None;
                }
                Some((
                    u.host_str()?.trim_matches(['[', ']']).to_owned(),
                    u.port_or_known_default()?,
                ))
            }
        }
    }
    fn valid(&self) -> bool {
        if matches!(self, Self::Database) {
            return true;
        }
        if matches!(self,Self::Http{url} if url.len()>1024)
            || matches!(self,Self::Tcp{address} if address.len()>260)
        {
            return false;
        }
        let Some((h, p)) = self.target() else {
            return false;
        };
        if trusted(&h, p) {
            return true;
        }
        if let Ok(ip) = h.parse() {
            return public_ip(ip);
        }
        h.len() <= 253
            && h.contains('.')
            && h.split('.').all(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            && !h.ends_with(".local")
            && !h.ends_with(".internal")
            && !h.ends_with(".localhost")
    }
    // Resolve afresh on every probe. Pass exactly the vetted socket address to the transport.
    pub async fn resolve(&self) -> Option<(String, SocketAddr)> {
        let (host, port) = self.target()?;
        let mut valid = lookup_host((host.as_str(), port))
            .await
            .ok()?
            .filter(|a| trusted(&host, port) || public_ip(a.ip()))
            .collect::<Vec<_>>();
        valid.sort_by_key(SocketAddr::is_ipv6);
        Some((host, valid.into_iter().next()?))
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Grant {
    owner: String,
    hash: [u8; 32],
    until: u64,
}
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Catalog {
    pub checks: Vec<Check>,
    grant: Option<Grant>,
}
pub struct Registry {
    pub catalog: Catalog,
    file: PathBuf,
}
impl Catalog {
    fn add(&mut self, mut input: Input) -> Result<String, Status> {
        input.name = input.name.trim().to_string();
        if input.name.is_empty()
            || input.name.chars().count() > 48
            || input.name.chars().any(char::is_control)
            || !input.probe.valid()
        {
            return Err(Status::UNPROCESSABLE_ENTITY);
        }
        if self.checks.len() >= 32
            || self
                .checks
                .iter()
                .any(|c| c.input.name.eq_ignore_ascii_case(&input.name))
        {
            return Err(Status::CONFLICT);
        }
        let id = auth::random();
        self.checks.push(Check {
            id: id.clone(),
            input,
        });
        Ok(id)
    }
    pub fn token_until(&self) -> Option<u64> {
        self.grant
            .as_ref()
            .filter(|v| v.until > now())
            .map(|v| v.until)
    }
    fn token_owner(&self, key: &str) -> Option<String> {
        let g = self.grant.as_ref()?;
        let digest: [u8; 32] = Sha256::digest(key.as_bytes()).into();
        (g.until > now() && digest == g.hash).then(|| g.owner.clone())
    }
}
impl Registry {
    pub fn open(file: PathBuf, defaults: &str) -> anyhow::Result<Self> {
        if file.try_exists()? {
            let catalog: Catalog = serde_json::from_slice(&fs::read(&file)?)?;
            anyhow::ensure!(
                catalog.checks.len() <= 32 && catalog.checks.iter().all(|c| c.input.probe.valid())
            );
            return Ok(Self { catalog, file });
        }
        let mut catalog = Catalog::default();
        for input in serde_json::from_str::<Vec<Input>>(defaults)? {
            catalog
                .add(input)
                .map_err(|_| anyhow::anyhow!("Invalid initial service"))?;
        }
        let r = Self { catalog, file };
        r.persist(&r.catalog)?;
        Ok(r)
    }
    fn persist(&self, c: &Catalog) -> std::io::Result<()> {
        let tmp = self.file.with_extension("new");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(c)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, &self.file)
    }
    fn change<T>(
        &mut self,
        op: impl FnOnce(&mut Catalog) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let mut next = self.catalog.clone();
        let result = op(&mut next)?;
        self.persist(&next)
            .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
        self.catalog = next;
        Ok(result)
    }
}
fn same_origin(h: &HeaderMap) -> Result<(), Status> {
    if h.get(header::ORIGIN).and_then(|x| x.to_str().ok()) == Some(ORIGIN)
        && h.get("x-monitor-request").is_some_and(|v| v == "1")
    {
        Ok(())
    } else {
        Err(Status::FORBIDDEN)
    }
}
async fn authorize(s: &App, h: &HeaderMap, write: bool) -> Result<(), Status> {
    if let Some(header) = h.get(header::AUTHORIZATION) {
        let key = header
            .to_str()
            .ok()
            .and_then(|x| x.strip_prefix("Bearer "))
            .ok_or(Status::UNAUTHORIZED)?;
        let who = s
            .registry
            .lock()
            .unwrap()
            .catalog
            .token_owner(key)
            .ok_or(Status::UNAUTHORIZED)?;
        if !auth::permitted(s, &who).await?
            || s.registry
                .lock()
                .unwrap()
                .catalog
                .token_owner(key)
                .is_none()
        {
            return Err(Status::FORBIDDEN);
        }
    } else {
        auth::check(s, h).await?;
        if write {
            same_origin(h)?
        }
    }
    Ok(())
}
pub async fn list(State(s): State<App>, h: HeaderMap) -> Result<Json<Value>, Status> {
    authorize(&s, &h, false).await?;
    Ok(Json(json!(s.registry.lock().unwrap().catalog.checks)))
}
pub async fn add(
    State(s): State<App>,
    h: HeaderMap,
    Json(input): Json<Input>,
) -> Result<(Status, Json<Value>), Status> {
    authorize(&s, &h, true).await?;
    let id = s.registry.lock().unwrap().change(|c| c.add(input))?;
    s.public_cache.lock().unwrap().take();
    s.refresh.notify_one();
    Ok((Status::CREATED, Json(json!({"id":id}))))
}
pub async fn remove(
    State(s): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Status, Status> {
    authorize(&s, &h, true).await?;
    s.registry.lock().unwrap().change(|c| {
        let i = c
            .checks
            .iter()
            .position(|v| v.id == id)
            .ok_or(Status::NOT_FOUND)?;
        c.checks.remove(i);
        Ok(())
    })?;
    s.public_cache.lock().unwrap().take();
    Ok(Status::NO_CONTENT)
}
pub async fn token(
    State(s): State<App>,
    h: HeaderMap,
    method: axum::http::Method,
) -> Result<Json<Value>, Status> {
    let owner = auth::check(&s, &h).await?;
    same_origin(&h)?;
    let revoke = method == axum::http::Method::DELETE;
    let key = auth::random();
    let until = now() + 30 * 86400;
    s.registry.lock().unwrap().change(|c| {
        c.grant = (!revoke).then(|| Grant {
            owner,
            hash: Sha256::digest(key.as_bytes()).into(),
            until,
        });
        Ok(())
    })?;
    Ok(Json(if revoke {
        json!({})
    } else {
        json!({"token":key,"until":until})
    }))
}
#[cfg(test)]
impl Registry {
    pub fn test() -> Self {
        Self {
            catalog: Catalog::default(),
            file: PathBuf::new(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_survives_restart_and_empty_is_valid() {
        let path = env::temp_dir().join(format!("monitor-{}.json", auth::random()));
        let seed = include_str!("../deploy/checks.json");
        let mut r = Registry::open(path.clone(), seed).unwrap();
        assert_eq!(r.catalog.checks.len(), 3);
        let input = Input {
            name: "Site".into(),
            probe: Probe::Http {
                url: "https://example.com/health".into(),
            },
        };
        let id = r.change(|c| c.add(input.clone())).unwrap();
        assert_eq!(r.change(|c| c.add(input)), Err(Status::CONFLICT));
        let mut r = Registry::open(path.clone(), seed).unwrap();
        assert_eq!(r.catalog.checks[3].id, id);
        r.change(|c| {
            c.checks.clear();
            Ok(())
        })
        .unwrap();
        assert!(
            Registry::open(path.clone(), seed)
                .unwrap()
                .catalog
                .checks
                .is_empty()
        );
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn destinations() {
        for url in [
            "file:///etc/passwd",
            "http://127.1/",
            "http://169.254.169.254/",
            "http://[::1]",
            "http://[::ffff:127.0.0.1]",
            "https://user:pw@example.com",
            "http://10.1.2.3",
            "http://maggot-iam-web:9000",
        ] {
            assert!(!Probe::Http { url: url.into() }.valid(), "{url}")
        }
        assert!(
            Probe::Tcp {
                address: "example.org:443".into()
            }
            .valid()
        );
        assert!(
            !Probe::Tcp {
                address: "localhost:22".into()
            }
            .valid()
        );
        assert!(
            !Probe::Tcp {
                address: "127.0.0.1:80".into()
            }
            .valid()
        );
    }
    #[test]
    fn scoped_token_expires() {
        let mut catalog = Catalog {
            checks: vec![],
            grant: Some(Grant {
                hash: Sha256::digest(b"test").into(),
                owner: "user".into(),
                until: now() + 60,
            }),
        };
        assert!(catalog.token_owner("bad").is_none());
        assert_eq!(catalog.token_owner("test").as_deref(), Some("user"));
        catalog.grant.as_mut().unwrap().until = 0;
        assert!(catalog.token_owner("test").is_none());
        assert!(same_origin(&HeaderMap::new()).is_err());
    }
}
