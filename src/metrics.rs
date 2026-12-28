use super::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::VecDeque, fs, time::Instant};
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::registry::{Check, Probe};
use std::collections::HashMap;
async fn measure(s: &App, c: &Check) -> Option<u64> {
    let start = Instant::now();
    let ok = timeout(Duration::from_secs(3), async {
        let probe = &c.input.probe;
        if matches!(probe, Probe::Database) {
            return sqlx::query("SELECT 1").execute(&s.db).await.is_ok();
        }
        let Some((host, addr)) = probe.resolve().await else {
            return false;
        };
        match probe {
            Probe::Http { url } => {
                let Ok(client) = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .resolve(&host, addr)
                    .build()
                else {
                    return false;
                };
                client
                    .get(url)
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
            }
            Probe::Tcp { .. } => tokio::net::TcpStream::connect(addr).await.is_ok(),
            Probe::Database => unreachable!(),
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
    net: Option<(u64, u64)>,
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
fn read(name: &str) -> Option<String> {
    fs::read_to_string(format!("/host/{name}")).ok()
}

pub fn network() -> Option<(u64, u64)> {
    let rx = read("network/rx_bytes")?.trim().parse().ok()?;
    let tx = read("network/tx_bytes")?.trim().parse().ok()?;
    Some((rx, tx))
}

fn host(prev: &mut Option<Counters>) -> Option<Host> {
    sample_host(prev, read, disk()?, network(), now())
}

fn sample_host(
    prev: &mut Option<Counters>,
    read: impl Fn(&str) -> Option<String>,
    (disk, free): (u64, u64),
    net: Option<(u64, u64)>,
    t: u64,
) -> Option<Host> {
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
    let raw = Counters {
        ticks: parts.iter().sum(),
        idle: parts.get(3)? + parts.get(4)?,
        net,
        t,
    };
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
        if let Some(dt) = raw.t.checked_sub(old.t).filter(|x| *x > 0)
            && let (Some((rx, tx)), Some((old_rx, old_tx))) = (raw.net, old.net)
        {
            v.rx = rx.checked_sub(old_rx).map(|n| n / dt);
            v.tx = tx.checked_sub(old_tx).map(|n| n / dt);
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
struct Sample {
    t: u64,
    ms: HashMap<String, Option<u64>>,
    host: Option<Host>,
}
#[derive(Default)]
pub struct History {
    samples: VecDeque<Sample>,
    prev: Option<Counters>,
}
impl History {
    fn push(&mut self, v: Sample) {
        self.samples.retain(|x| v.t.saturating_sub(x.t) < 3600);
        if self.samples.len() >= 240 {
            self.samples.pop_front();
        }
        self.samples.push_back(v)
    }
    pub fn snapshot(&self, t: u64, checks: &[Check], admin: bool) -> Value {
        let names: Vec<_> = checks.iter().map(|c| &c.input.name).collect();
        let samples: Vec<_> = self
            .samples
            .iter()
            .map(|s| {
                // -1 = not monitored, null = attempted but failed. Public samples have no latency.
                let ms: Vec<_> = checks
                    .iter()
                    .map(|c| match s.ms.get(&c.id) {
                        None => json!(-1),
                        Some(None) => Value::Null,
                        Some(Some(ms)) => json!(if admin { *ms } else { 1 }),
                    })
                    .collect();
                if admin {
                    json!({"t":s.t,"ms":ms,"host":s.host})
                } else {
                    json!({"t":s.t,"up":ms})
                }
            })
            .collect();
        let mut value = json!({"now":t,"names":names,"samples":samples});
        if admin {
            let latest = self.samples.iter().rev().find(|s| s.host.is_some());
            value["last"] = json!(latest.map(|x| x.t));
            value["host"] = json!(
                latest
                    .filter(|x| t.saturating_sub(x.t) <= 45)
                    .and_then(|x| x.host.as_ref())
            );
            value["checks"] = json!(checks);
        }
        value
    }
}
pub async fn collect(s: &App) {
    let t = now();
    let host = host(&mut s.data.lock().unwrap().prev);
    let mut tasks = tokio::task::JoinSet::new();
    for c in s.registry.lock().unwrap().catalog.checks.clone() {
        let s = s.clone();
        tasks.spawn(async move {
            let ms = measure(&s, &c).await;
            (c.id, ms)
        });
    }
    let mut ms = HashMap::new();
    while let Some(r) = tasks.join_next().await {
        if let Ok((id, m)) = r {
            ms.insert(id, m);
        }
    }
    s.data.lock().unwrap().push(Sample { t, ms, host });
}
pub async fn run(s: App) {
    let mut timer = interval(Duration::from_secs(15));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {_=timer.tick()=>{},_=s.refresh.notified()=>{timer.reset();}}
        collect(&s).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_or_reset_network_does_not_drop_other_host_metrics() {
        let mut prev = None;
        let mut sample = |t, net| {
            sample_host(
                &mut prev,
                |name| match name {
                    "stat" => Some(format!("cpu  {t} 0 0 {t} 0 0 0 0\ncpu0 0\n")),
                    "meminfo" => Some("MemTotal: 1024 kB\nMemAvailable: 512 kB\n".into()),
                    "loadavg" => Some("0.30 0.25 0.10".into()),
                    "uptime" => Some("123.12 45".into()),
                    _ => None,
                },
                (100, 50),
                net,
                t,
            )
            .unwrap()
        };
        assert_eq!(sample(10, Some((100, 200))).rx, None);
        let missing = sample(20, None);
        assert_eq!((missing.rx, missing.tx), (None, None));
        assert_eq!(missing.cpu, Some(50.0));
        assert_eq!((missing.available, missing.free), (512 * 1024, 50));
        assert_eq!(sample(30, Some((300, 400))).tx, None);
        let live = sample(40, Some((350, 480)));
        assert_eq!((live.rx, live.tx), (Some(5), Some(8)));
        let reset = sample(50, Some((1, 2)));
        assert_eq!((reset.rx, reset.tx), (None, None));
    }

    #[test]
    fn bounded_and_private() {
        let mut h = History::default();
        let check = Check {
            id: "one".into(),
            input: serde_json::from_str(
                r#"{"name":"demo","kind":"http","url":"https://private.example"}"#,
            )
            .unwrap(),
        };
        let checks = [check];
        for t in 0..300 {
            h.push(Sample {
                t,
                host: Some(Host::default()),
                ms: HashMap::from([("one".into(), Some(789))]),
            })
        }
        assert_eq!(h.samples.len(), 240);
        assert!(h.snapshot(344, &checks, true)["host"].is_object());
        assert!(h.snapshot(345, &checks, true)["host"].is_null());
        let public = h.snapshot(300, &checks, false);
        assert_eq!(public["samples"][0], json!({"t":60,"up":[1]}));
        for key in ["host", "private.example", "789", "checks", "ms"] {
            assert!(!public.to_string().contains(key))
        }
        let mut renamed = checks;
        renamed[0].id = "replacement".into();
        assert_eq!(h.snapshot(300, &renamed, false)["samples"][0]["up"][0], -1);
    }
}
