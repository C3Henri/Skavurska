use std::io::{BufRead, BufReader};
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::*;

static PROGRAM: &[u8] = include_bytes!("../../assets/cloudflared.exe");
const PREFIX: &str = "skavurska-tunel-";

struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

struct Job(HANDLE);
impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// Se este app morrer, mesmo à força, o Windows encerra o túnel junto.
unsafe fn leash(child: HANDLE) -> windows::core::Result<Job> {
    let job = Job(CreateJobObjectW(None, None)?);
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    SetInformationJobObject(
        job.0,
        JobObjectExtendedLimitInformation,
        &info as *const _ as _,
        size_of_val(&info) as u32,
    )?;
    AssignProcessToJobObject(job.0, child)?;
    Ok(job)
}

fn refused(line: &str) -> bool {
    line.contains(" 429") || line.contains("Too Many Requests")
}

fn address(line: &str) -> Option<String> {
    let at = line.find("https://")? + 8;
    let host: String = line[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || ".-".contains(*c))
        .collect();
    (host.ends_with(".trycloudflare.com") && !host.starts_with("api."))
        .then(|| format!("wss://{host}"))
}

pub fn run(
    port: u16,
    stop: &AtomicBool,
    busy: impl Fn() -> bool,
    tell: impl Fn(Option<String>, &'static str),
) {
    if crate::local() {
        return tell(Some(format!("ws://127.0.0.1:{port}")), "");
    }
    sweep();
    supervise(
        stop,
        &busy,
        &tell,
        || once(port, stop, &tell).unwrap_or(End::Down),
        |d| rest(stop, d),
    );
}

fn sweep() {
    for e in std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        if e.file_name().to_string_lossy().starts_with(PREFIX) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn rest(stop: &AtomicBool, wait: Duration) {
    let start = Instant::now();
    while !stop.load(Relaxed) && start.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn supervise(
    stop: &AtomicBool,
    busy: &impl Fn() -> bool,
    tell: &impl Fn(Option<String>, &'static str),
    mut attempt: impl FnMut() -> End,
    mut rest: impl FnMut(Duration),
) {
    let mut fails = 0;
    while !stop.load(Relaxed) {
        let start = Instant::now();
        let end = attempt();
        if stop.load(Relaxed) {
            return;
        }
        fails = if start.elapsed() > Duration::from_secs(120) {
            1
        } else {
            fails + 1
        };
        let (note, wait) = pause(end, fails);
        tell(None, note);
        rest(wait);
        while !busy() && !stop.load(Relaxed) {
            rest(Duration::from_millis(300));
        }
    }
}

// Insistir contra o limite da Cloudflare só prolonga o bloqueio.
fn pause(end: End, fails: u32) -> (&'static str, Duration) {
    let (note, secs) = match end {
        End::Limit => ("Cloudflare no limite", 600 * fails.min(3)),
        End::Down => (
            "Refazendo a conexão",
            [5, 15, 60, 180][fails.clamp(1, 4) as usize - 1],
        ),
    };
    (note, Duration::from_secs(secs as u64))
}

// Once the tunnel is up, Cloudflare can take minutes to publish its address.
// Asking for a new one restarts that wait, so it pays to hold on to this one.
fn patience(up: bool) -> Duration {
    Duration::from_secs(if up { 15 * 60 } else { 45 })
}

// Ask often at first, then ease off.
fn pace(waited: Duration) -> Duration {
    Duration::from_millis(if waited < Duration::from_secs(60) {
        2500
    } else {
        5000
    })
}

#[derive(Clone, Copy)]
enum End {
    Limit,
    Down,
}

fn once(
    port: u16,
    stop: &AtomicBool,
    tell: &impl Fn(Option<String>, &'static str),
) -> std::io::Result<End> {
    let name: String = super::ticket::random::<8>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let dir = Files(std::env::temp_dir().join(format!("{PREFIX}{name}")));
    std::fs::create_dir_all(&dir.0)?;
    let (exe, config) = (dir.0.join("cloudflared.exe"), dir.0.join("vazio.yml"));
    std::fs::write(&exe, PROGRAM)?;
    std::fs::write(&config, "no-autoupdate: true\n")?;
    let mut child = Command::new(&exe)
        .arg("tunnel")
        .arg("--config")
        .arg(&config)
        .args([
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{port}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn()?;
    let job = unsafe { leash(HANDLE(child.as_raw_handle())) }
        .inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })
        .map_err(std::io::Error::other)?;
    // New attempt: clear the failure note so the screen shows progress again.
    tell(None, "");
    let (tx, rx) = mpsc::channel();
    let err = child.stderr.take();
    std::thread::spawn(move || {
        for l in err
            .into_iter()
            .flat_map(|e| BufReader::new(e).lines())
            .map_while(|l| l.ok())
        {
            if tx.send(l).is_err() {
                // Continua lendo para o processo não travar no pipe.
            }
        }
    });
    let (mut url, mut up, start) = (None, false, Instant::now());
    let (mut announced, mut next, mut limit) = (false, None, false);
    while !stop.load(Relaxed) && child.try_wait()?.is_none() {
        if let Ok(l) = rx.recv_timeout(Duration::from_millis(100)) {
            limit |= url.is_none() && refused(&l);
            url = url.or_else(|| address(&l));
            up |= l.contains("Registered tunnel connection");
        }
        if up && next.is_none() {
            // Perguntar cedo demais faz a Cloudflare guardar o "não existe".
            next = Some(Instant::now() + Duration::from_millis(3500));
        }
        let due = next.is_some_and(|t| Instant::now() >= t);
        if let (true, false, Some(u)) = (due, announced, &url) {
            if super::wire::reachable(u) {
                announced = true;
                tell(url.clone(), "");
            } else {
                next = Some(Instant::now() + pace(start.elapsed()));
            }
        }

        // Still unreachable after all that: better to ask for another address.
        if limit || !announced && start.elapsed() > patience(up) {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    // O motivo pode ter chegado junto com o fim do processo.
    while let Ok(l) = rx.recv_timeout(Duration::from_millis(100)) {
        limit |= url.is_none() && refused(&l);
    }
    drop(job);
    Ok(if limit && url.is_none() {
        End::Limit
    } else {
        End::Down
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn finds_the_address_in_the_log() {
        assert_eq!(
            address("INF |  https://red-fish-blue.trycloudflare.com   |").unwrap(),
            "wss://red-fish-blue.trycloudflare.com"
        );
        assert!(address("POST https://api.trycloudflare.com/tunnel").is_none());
        assert!(address("https://developers.cloudflare.com/x").is_none());
        assert!(refused("status code 429 Too Many Requests") && !refused("INF port=4290"));
    }

    #[test]
    fn waits_minutes_for_a_registered_address() {
        // On 2026-12-29 an address took 285 s to become reachable.
        assert!(patience(true) >= Duration::from_secs(600));
        assert_eq!(patience(false), Duration::from_secs(45));
        assert!(pace(Duration::from_secs(5)) < pace(Duration::from_secs(90)));
    }

    // Nada aqui chama a Cloudflare: as tentativas são de mentira.
    #[test]
    fn comes_back_after_a_drop_without_hammering() {
        let (stop, busy) = (AtomicBool::new(false), Cell::new(true));
        let (waits, notes) = (RefCell::new(vec![]), RefCell::new(vec![]));
        let ends = [
            End::Down,
            End::Down,
            End::Down,
            End::Down,
            End::Down,
            End::Limit,
        ];
        let tries = Cell::new(0);
        supervise(
            &stop,
            &|| busy.get(),
            &|url, note| {
                assert!(url.is_none());
                notes.borrow_mut().push(note);
            },
            || {
                assert!(busy.get(), "ninguém na sala, ninguém tenta");
                tries.set(tries.get() + 1);
                if tries.get() > ends.len() {
                    stop.store(true, Relaxed);
                    return End::Down;
                }
                // Na última queda a sala já fechou.
                busy.set(tries.get() < ends.len());
                ends[tries.get() - 1]
            },
            |d| {
                waits.borrow_mut().push(d.as_millis() as u64);
                if waits.borrow().len() > 9 {
                    busy.set(true);
                }
            },
        );
        assert_eq!(
            waits.borrow()[..6],
            [5_000, 15_000, 60_000, 180_000, 180_000, 1_800_000]
        );
        assert!(waits.borrow()[6..].iter().all(|w| *w == 300));
        assert_eq!(tries.get(), 7);
        assert!(notes.borrow()[5].starts_with("Cloudflare"));
    }
}
