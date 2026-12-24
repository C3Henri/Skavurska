// Quais programas entram no som da tela inteira. O Windows só sabe captar tudo
// menos um programa; para tirar outros, cada um dos permitidos é captado à parte.

use super::source::{self, Source};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use windows::core::{w, Interface, Result, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;

// Nomes de executáveis em minúsculas, como "chrome.exe".
pub type Silent = Arc<Mutex<BTreeSet<String>>>;

pub struct Program {
    pub exe: String,
    pub name: String,
}

type Tree = HashMap<u32, (u32, String)>;

fn chain(tree: &Tree, pid: u32) -> Vec<u32> {
    let mut v = vec![pid];
    while let Some((up, _)) = tree.get(&v[v.len() - 1]) {
        if *up == 0 || v.contains(up) {
            break;
        }
        v.push(*up);
    }
    v
}

// Teams e outros tocam por um processo do WebView: vale quem o abriu.
fn owner(tree: &Tree, pid: u32) -> Option<(u32, &str)> {
    chain(tree, pid)
        .into_iter()
        .filter_map(|p| Some((p, tree.get(&p)?.1.as_str())))
        .find(|(_, exe)| *exe != "msedgewebview2.exe")
}

// Captar um programa leva junto os que ele abriu. Por isso quem abriu um
// silenciado também fica de fora: melhor faltar som do que vazar a reunião.
fn pick(tree: &Tree, sounding: &[u32], silent: &BTreeSet<String>, me: u32) -> Vec<u32> {
    let blocked: HashSet<u32> = tree
        .keys()
        .filter(|&&p| p == me || owner(tree, p).is_some_and(|o| silent.contains(o.1)))
        .flat_map(|&p| chain(tree, p))
        .collect();
    let fine: Vec<u32> = sounding
        .iter()
        .copied()
        .filter(|p| tree.contains_key(p) && !blocked.contains(p))
        .filter(|&p| !chain(tree, p).contains(&me))
        .collect();
    fine.iter()
        .copied()
        .filter(|&p| !chain(tree, p)[1..].iter().any(|a| fine.contains(a)))
        .collect()
}

unsafe fn born(pid: u32) -> Option<u64> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut t = [FILETIME::default(); 4];
    let [a, b, c, d] = &mut t;
    let ok = GetProcessTimes(h, a, b, c, d).is_ok();
    let _ = CloseHandle(h);
    ok.then_some((t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64)
}

unsafe fn tree() -> Result<Tree> {
    let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
    let mut e = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut tree = Tree::new();
    let mut more = Process32FirstW(snap, &mut e).is_ok();
    while more {
        let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(260);
        let exe = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
        tree.insert(e.th32ProcessID, (e.th32ParentProcessID, exe));
        more = Process32NextW(snap, &mut e).is_ok();
    }
    let _ = CloseHandle(snap);
    // O Windows reaproveita números: um "pai" mais novo que o filho é outro programa.
    let ages: HashMap<u32, u64> = tree.keys().filter_map(|&p| Some((p, born(p)?))).collect();
    for (pid, (up, _)) in tree.iter_mut() {
        if matches!((ages.get(pid), ages.get(up)), (Some(a), Some(b)) if b > a) {
            *up = 0;
        }
    }
    Ok(tree)
}

unsafe fn sounding() -> Result<Vec<u32>> {
    let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let outs = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut pids = vec![];
    for i in 0..outs.GetCount()? {
        let Ok(manager) = outs
            .Item(i)
            .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
        else {
            continue;
        };
        let all = manager.GetSessionEnumerator()?;
        for n in 0..all.GetCount()? {
            let Ok(s) = all
                .GetSession(n)
                .and_then(|s| s.cast::<IAudioSessionControl2>())
            else {
                continue;
            };
            let pid = s.GetProcessId().unwrap_or(0);
            if pid != 0 && !pids.contains(&pid) && s.GetState() != Ok(AudioSessionStateExpired) {
                pids.push(pid);
            }
        }
    }
    Ok(pids)
}

pub unsafe fn audible(silent: &BTreeSet<String>, me: u32) -> Result<Vec<u32>> {
    // Os sons antes da árvore: quem abrir no meio do caminho fica para a próxima.
    let playing = sounding()?;
    Ok(pick(&tree()?, &playing, silent, me))
}

unsafe fn describe(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let (mut b, mut n) = ([0u16; 1024], 1024);
    let got = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
    let _ = CloseHandle(h);
    got.ok()?;
    let path = HSTRING::from_wide(&b[..n as usize]);
    let size = GetFileVersionInfoSizeW(&path, None);
    let mut info = vec![0u8; size as usize];
    GetFileVersionInfoW(&path, None, size, info.as_mut_ptr() as _).ok()?;
    let (mut p, mut len) = (std::ptr::null_mut(), 0);
    let langs = w!("\\VarFileInfo\\Translation");
    if !VerQueryValueW(info.as_ptr() as _, langs, &mut p, &mut len).as_bool() || len < 4 {
        return None;
    }
    let lang = std::slice::from_raw_parts(p as *const u16, 2);
    let key = format!(
        "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
        lang[0], lang[1]
    );
    if !VerQueryValueW(info.as_ptr() as _, &HSTRING::from(key), &mut p, &mut len).as_bool() {
        return None;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(p as *const u16, len as usize));
    let text = text.trim_end_matches('\0').trim().to_string();
    (!text.is_empty()).then_some(text)
}

// Primeiro os já silenciados, depois quem tem som aberto e as outras janelas.
pub unsafe fn list(silent: &BTreeSet<String>) -> Vec<Program> {
    let tree = tree().unwrap_or_default();
    let mut pids = sounding().unwrap_or_default();
    for i in source::list() {
        if let Source::Window(w) = i.source {
            pids.push(source::owner(source::handle(w)));
        }
    }
    let mut all: Vec<Program> = vec![];
    for (pid, exe) in pids.into_iter().filter_map(|p| owner(&tree, p)) {
        if pid == std::process::id() || exe == "explorer.exe" || all.iter().any(|p| p.exe == exe) {
            continue;
        }
        all.push(Program {
            exe: exe.into(),
            name: describe(pid).unwrap_or_else(|| exe.trim_end_matches(".exe").into()),
        });
    }
    for exe in silent {
        if all.iter().all(|p| p.exe != *exe) {
            all.push(Program {
                exe: exe.clone(),
                name: exe.trim_end_matches(".exe").into(),
            });
        }
    }
    all.sort_by_key(|p| !silent.contains(&p.exe));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_gets_in() {
        let tree: Tree = [
            (10, 0, "explorer.exe"),
            (20, 10, "chrome.exe"),
            (21, 20, "chrome.exe"),
            (30, 10, "steam.exe"),
            (31, 30, "jogo.exe"),
            (40, 10, "ms-teams.exe"),
            (41, 40, "msedgewebview2.exe"),
            (50, 10, "skavurska.exe"),
            (51, 50, "filho.exe"),
        ]
        .into_iter()
        .map(|(p, up, exe)| (p, (up, exe.to_string())))
        .collect();
        let all = [10, 21, 30, 31, 41, 51];
        let ask = |names: &[&str]| {
            let s = names.iter().map(|n| n.to_string()).collect();
            pick(&tree, &all, &s, 50)
        };
        // O jogo já vem com a Steam: captar os dois dobraria o som.
        assert_eq!(ask(&["chrome.exe"]), [30, 41]);
        assert_eq!(ask(&["ms-teams.exe"]), [21, 30]);
        // Silenciar o jogo cala também a Steam, que o abriu; o contrário não.
        assert_eq!(ask(&["jogo.exe"]), [21, 41]);
        assert_eq!(ask(&["steam.exe"]), [21, 31, 41]);
    }
}
