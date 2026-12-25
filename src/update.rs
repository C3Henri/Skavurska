use crate::http;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/C3Henri/Skavurska/releases/latest";
const FILES: &str = "https://github.com/C3Henri/Skavurska/releases/download/";
pub const PAGE: &str = "https://github.com/C3Henri/Skavurska/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const HEAVY: u64 = 200 << 20;

#[derive(Clone, PartialEq, Debug)]
pub enum Found {
    // Já está no lugar: vale na próxima vez que abrir.
    Ready(String),
    // A pasta não deixa trocar o arquivo; a pessoa baixa pela página.
    Manual(String),
}

#[derive(Default)]
pub struct Update {
    pub found: Mutex<Option<Found>>,
    // Durante uma sala, nada é baixado: a internet é da transmissão.
    pub busy: AtomicBool,
}

struct Offer {
    version: String,
    url: String,
    size: u64,
    hash: String,
}

fn number(v: &str) -> Option<[u32; 3]> {
    let mut n = v.split('.').map(|x| x.parse().ok());
    let v = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(v)
}

fn offer(raw: &[u8], now: &str) -> Option<Offer> {
    let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
    if v["draft"] != false || v["prerelease"] != false {
        return None;
    }
    let version = v["tag_name"].as_str()?.strip_prefix('v')?.to_string();
    if number(&version)? <= number(now)? {
        return None;
    }
    let files = v["assets"].as_array()?;
    let file = files.iter().find(|f| f["name"] == "Skavurska.exe")?;
    let hash = file["digest"].as_str()?.strip_prefix("sha256:")?;
    let size = file["size"].as_u64().filter(|n| (1..=HEAVY).contains(n))?;
    Some(Offer {
        url: format!("{FILES}v{version}/Skavurska.exe"),
        hash: hash.to_lowercase(),
        version,
        size,
    })
}

// Grava só o que tiver o tamanho e o SHA-256 publicados.
fn save(
    o: &Offer,
    to: &Path,
    get: impl FnOnce(&mut dyn FnMut(&[u8]) -> bool) -> Option<()>,
) -> bool {
    let Ok(mut file) = fs::File::create(to) else {
        return false;
    };
    let (mut sum, mut size) = (Sha256::new(), 0);
    let got = get(&mut |part| {
        size += part.len() as u64;
        sum.update(part);
        size <= o.size && file.write_all(part).is_ok()
    });
    let hash: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let good = got.is_some() && size == o.size && hash == o.hash && file.sync_all().is_ok();
    drop(file);
    if !good {
        let _ = fs::remove_file(to);
    }
    good
}

// O Windows deixa renomear um programa aberto, mas não apagar.
fn swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    let old = exe.with_extension("old");
    fs::rename(exe, &old)?;
    fs::rename(new, exe).inspect_err(|_| {
        let _ = fs::rename(&old, exe);
    })
}

fn clean(exe: &Path) -> bool {
    let old = exe.with_extension("old");
    for _ in 0..20 {
        if !old.exists() || fs::remove_file(&old).is_ok() {
            return true;
        }
        // A versão anterior ainda está fechando.
        thread::sleep(Duration::from_millis(500));
    }
    false
}

fn attempt(u: &Update, exe: &Path) -> Option<Found> {
    let mut raw = vec![];
    http::fetch(LATEST, false, |part| {
        raw.extend_from_slice(part);
        raw.len() < 1 << 20
    })?;
    let o = offer(&raw, VERSION)?;
    let new = exe.with_extension("new");
    if fs::File::create(&new).is_err() {
        return Some(Found::Manual(o.version));
    }
    let good = save(&o, &new, |sink| {
        http::fetch(&o.url, true, |part| !u.busy.load(Relaxed) && sink(part))
    });
    if !good {
        return None;
    }
    if swap(exe, &new).is_err() {
        let _ = fs::remove_file(&new);
        return Some(Found::Manual(o.version));
    }
    Some(Found::Ready(o.version))
}

pub fn watch(wake: impl Fn() + Send + 'static) -> Arc<Update> {
    let update = Arc::new(Update::default());
    let u = update.clone();
    if crate::local() {
        return update;
    }
    thread::spawn(move || {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // Outra janela aberta na versão anterior: ela já se atualizou.
        if !clean(&exe) {
            return;
        }
        loop {
            while u.busy.load(Relaxed) {
                thread::sleep(Duration::from_secs(5));
            }
            if let Some(found) = attempt(&u, &exe) {
                *u.found.lock().unwrap() = Some(found);
                return wake();
            }
            // Parou por causa de uma sala: tenta de novo assim que ela acabar.
            if !u.busy.load(Relaxed) {
                thread::sleep(Duration::from_secs(4 * 3600));
            }
        }
    });
    update
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, size: usize, hash: &str) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"assets":[
            {{"name":"Skavurska-Setup.msi","size":1,"digest":"sha256:00"}},
            {{"name":"Skavurska.exe","size":{size},"digest":"sha256:{hash}"}}]}}"#
        )
        .into_bytes()
    }

    #[test]
    fn only_a_newer_version_counts() {
        let newer = |tag| offer(&release(tag, 9, "ab"), "0.9.0").map(|o| o.url);
        assert_eq!(
            newer("v0.10.0").unwrap(),
            "https://github.com/C3Henri/Skavurska/releases/download/v0.10.0/Skavurska.exe"
        );
        assert!(newer("v1.0.0").is_some());
        for tag in [
            "v0.9.0",
            "v0.8.9",
            "0.9.1",
            "v0.9",
            "v0.9.1.2",
            "v0.9.x",
            "v9/../../x",
        ] {
            assert!(newer(tag).is_none(), "{tag}");
        }
        let early = String::from_utf8(release("v2.0.0", 9, "ab")).unwrap();
        let early = early.replace(r#""prerelease":false"#, r#""prerelease":true"#);
        assert!(offer(early.as_bytes(), "0.9.0").is_none());
        assert!(offer(&release("v2.0.0", 999 << 20, "ab"), "0.9.0").is_none());
        assert!(offer(b"limite de consultas", "0.9.0").is_none());
    }

    #[test]
    fn swaps_a_running_program() {
        let dir = std::env::temp_dir().join(format!("skavurska-troca-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (exe, new) = (dir.join("App.exe"), dir.join("App.new"));
        // Um programa do Windows que fica aberto sem janela.
        fs::copy("C:/Windows/System32/ping.exe", &exe).unwrap();
        let mut open = std::process::Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let next = vec![7u8; 200_000];
        let hash: String = Sha256::digest(&next)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let send = |data: Vec<u8>, whole: bool| {
            move |sink: &mut dyn FnMut(&[u8]) -> bool| {
                data.chunks(9000).all(sink).then_some(()).filter(|_| whole)
            }
        };
        let o = offer(&release("v1.0.0", next.len(), &hash), "0.9.0").unwrap();
        let mut wrong = next.clone();
        wrong[5] = 8;
        let long = [&next[..], &[1]].concat();
        for (data, whole) in [
            (wrong, true),
            (long, true),
            (next[..100_000].to_vec(), true),
            (next.clone(), false),
        ] {
            assert!(!save(&o, &new, send(data, whole)) && !new.exists());
        }
        assert!(save(&o, &new, send(next.clone(), true)));
        swap(&exe, &new).unwrap();
        assert!(fs::read(&exe).unwrap() == next && exe.with_extension("old").exists());
        assert!(open.try_wait().unwrap().is_none(), "continua aberto");
        // Sem arquivo novo, o programa volta para o lugar.
        open.kill().unwrap();
        open.wait().unwrap();
        assert!(clean(&exe) && swap(&exe, &new).is_err());
        assert!(fs::read(&exe).unwrap() == next);
        fs::remove_dir_all(&dir).unwrap();
    }

    // Consulta o GitHub de verdade e baixa a última versão, sem instalar nada.
    #[test]
    #[ignore]
    fn github() {
        let mut raw = vec![];
        http::fetch(LATEST, false, |p| {
            raw.extend_from_slice(p);
            true
        })
        .expect("consulta");
        let o = offer(&raw, "0.0.1").expect("versão");
        let to = std::env::temp_dir().join("skavurska-github.new");
        assert!(save(&o, &to, |sink| http::fetch(&o.url, true, |p| sink(p))));
        println!("{} com {} bytes conferidos", o.version, o.size);
        fs::remove_file(to).unwrap();
    }
}
