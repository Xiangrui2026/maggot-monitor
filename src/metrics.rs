use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::VecDeque, fs, time::Instant};
use tokio::time::{MissedTickBehavior, interval, timeout};

#[derive(Clone, Deserialize)]
pub struct Check {
    name: String,
    #[serde(flatten)]
    probe: Probe,
}
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Probe {
    Http { url: String },
    Tcp { address: String },
    Database,
}
pub fn config() -> anyhow::Result<Vec<Check>> {
    let checks: Vec<Check> = serde_json::from_slice(&fs::read("/checks.json")?)?;
    anyhow::ensure!((1..=32).contains(&checks.len()));
    for (i, c) in checks.iter().enumerate() {
        anyhow::ensure!(
            !c.name.trim().is_empty()
                && c.name.len() <= 90
                && !checks[..i].iter().any(|x| x.name == c.name)
        );
        if let Probe::Http { url } = &c.probe {
            let u = reqwest::Url::parse(url)?;
            anyhow::ensure!(
                matches!(u.scheme(), "http" | "https")
                    && u.username().is_empty()
                    && u.password().is_none()
            );
        }
    }
    Ok(checks)
}
async fn measure(s: &App, c: &Check) -> Option<u64> {
    let start = Instant::now();
    let ok = timeout(Duration::from_secs(3), async {
        match &c.probe {
            Probe::Http { url } => s
                .client
                .get(url)
                .send()
                .await
                .is_ok_and(|r| r.status().is_success()),
            Probe::Tcp { address } => tokio::net::TcpStream::connect(address).await.is_ok(),
            Probe::Database => sqlx::query("SELECT 1").execute(&s.db).await.is_ok(),
        }
    })
    .await
    .unwrap_or(false);
    ok.then(|| (start.elapsed().as_millis() as u64).max(1))
}
#[derive(Default, Clone, Serialize)]
struct Host {
    cpu: Option<f64>,
    cores: usize,
    load: f64,
    mem: u64,
    available: u64,
    disk: u64,
    free: u64,
    rx: Option<u64>,
    tx: Option<u64>,
    uptime: u64,
}
#[derive(Default)]
struct Counters {
    ticks: u64,
    idle: u64,
    rx: u64,
    tx: u64,
    t: u64,
}
#[cfg(target_os = "linux")]
fn disk() -> Option<(u64, u64)> {
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // statvfs writes a complete struct on success. This empty mount is on the VPS root partition.
    let st = unsafe {
        if libc::statvfs(c"/host/root".as_ptr(), st.as_mut_ptr()) != 0 {
            return None;
        }
        st.assume_init()
    };
    Some((st.f_blocks * st.f_frsize, st.f_bavail * st.f_frsize))
}
#[cfg(not(target_os = "linux"))]
fn disk() -> Option<(u64, u64)> {
    None
}
fn host(prev: &mut Option<Counters>) -> Option<Host> {
    let read = |s: &str| fs::read_to_string(format!("/host/{s}")).ok();
    let stat = read("stat")?;
    let parts = stat
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mem = read("meminfo")?;
    let field = |k: &str| {
        mem.lines()
            .find(|s| s.starts_with(k))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    };
    let iface = env::var("INTERFACE").unwrap_or_else(|_| "eth0".to_string());
    let dev = read("dev")?;
    let mut net = dev
        .lines()
        .find_map(|s| s.trim().split_once(':').filter(|(k, _)| *k == iface))?
        .1
        .split_whitespace();
    let raw = Counters {
        ticks: parts.iter().sum(),
        idle: parts.get(3)? + parts.get(4)?,
        rx: net.next()?.parse().ok()?,
        tx: net.nth(7)?.parse().ok()?,
        t: now(),
    };
    let (disk, free) = disk()?;
    let mut v = Host {
        cores: stat
            .lines()
            .filter(|s| s.starts_with("cpu") && s.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
            .count(),
        mem: field("MemTotal:")?,
        available: field("MemAvailable:")?,
        disk,
        free,
        load: read("loadavg")?.split_whitespace().next()?.parse().ok()?,
        uptime: read("uptime")?.split('.').next()?.parse().ok()?,
        ..Host::default()
    };
    if let Some(old) = prev.as_ref() {
        if let Some(dt) = raw.t.checked_sub(old.t).filter(|x| *x > 0) {
            v.rx = raw.rx.checked_sub(old.rx).map(|n| n / dt);
            v.tx = raw.tx.checked_sub(old.tx).map(|n| n / dt);
        }
        if let Some(total) = raw.ticks.checked_sub(old.ticks).filter(|x| *x > 0) {
            v.cpu = raw
                .idle
                .checked_sub(old.idle)
                .map(|idle| 100.0 * total.saturating_sub(idle) as f64 / total as f64)
        }
    }
    *prev = Some(raw);
    Some(v)
}
#[derive(Serialize)]
struct Sample {
    t: u64,
    ms: Vec<Option<u64>>,
    host: Option<Host>,
}
#[derive(Default)]
pub struct History {
    samples: VecDeque<Sample>,
    prev: Option<Counters>,
    names: Vec<String>,
}
impl History {
    fn push(&mut self, v: Sample) {
        self.samples.retain(|x| v.t.saturating_sub(x.t) < 3600);
        if self.samples.len() >= 240 {
            self.samples.pop_front();
        }
        self.samples.push_back(v)
    }
    pub fn snapshot(&self, t: u64) -> Value {
        let latest = self.samples.iter().rev().find(|s| s.host.is_some());
        json!({"now":t,"names":self.names,"last":latest.map(|x|x.t),
 "host":latest.filter(|x|t.saturating_sub(x.t)<=45).and_then(|x|x.host.as_ref()),"samples":self.samples})
    }
}
pub async fn collect(s: &App) {
    let t = now();
    let host = host(&mut s.data.lock().unwrap().prev);
    let mut tasks = tokio::task::JoinSet::new();
    for (i, c) in s.checks.iter().enumerate() {
        let s = s.clone();
        let c = c.clone();
        tasks.spawn(async move { (i, measure(&s, &c).await) });
    }
    let mut ms = vec![None; s.checks.len()];
    while let Some(r) = tasks.join_next().await {
        if let Ok((i, m)) = r {
            ms[i] = m
        }
    }
    let mut data = s.data.lock().unwrap();
    data.names = s.checks.iter().map(|c| c.name.clone()).collect();
    data.push(Sample { t, ms, host })
}
pub async fn run(s: App) {
    let mut timer = interval(Duration::from_secs(15));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        collect(&s).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_expiring() {
        let mut h = History::default();
        for t in 0..300 {
            h.push(Sample {
                t,
                host: Some(Host::default()),
                ms: vec![None],
            })
        }
        assert_eq!(h.samples.len(), 240);
        assert!(h.snapshot(344)["host"].is_object());
        assert!(h.snapshot(345)["host"].is_null());
    }
    #[test]
    fn checks_parse() {
        let c: Vec<Check> = serde_json::from_str(include_str!("../deploy/checks.json")).unwrap();
        assert!(c.len() >= 3);
        assert!(
            serde_json::from_str::<Check>(r#"{"kind":"tcp","address":"db:123","name":"db"}"#)
                .is_ok()
        )
    }
}
