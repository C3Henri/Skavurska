use super::*;
use std::thread;
use windows::Win32::{Media::MediaFoundation::*, System::Com::*};

impl App {
    // Com SKAVURSKA_PREVIEW=pasta, guarda uma imagem de cada tela.
    unsafe fn photo(&mut self, name: &str) {
        self.last = Instant::now();
        // São três imagens em rodízio: a que se lê é a mais antiga.
        // A pausa evita que o Windows descarte um desenho.
        for _ in 0..4 {
            self.draw();
            thread::sleep(Duration::from_millis(20));
        }
        let Ok(dir) = std::env::var("SKAVURSKA_PREVIEW") else {
            return;
        };
        let st = &self.stage;
        let bytes = crate::media::read(&st.dev, &st.ctx, &st.target.as_ref().unwrap().0);
        let pixels: Vec<u8> = bytes
            .into_iter()
            .flat_map(|[b, g, r, _]| [r, g, b, 255])
            .collect();
        let (w, h) = st.size;
        let kind = image::ColorType::Rgba8;
        image::save_buffer(format!("{dir}/{name}.png"), &pixels, w, h, kind).unwrap();
    }

    unsafe fn overlay_photo(&mut self, name: &str) {
        self.overlay_draw();
        let (bytes, (w, h)) = self.over.pixels();
        // O canto fica transparente: o jogo aparece em volta.
        assert_eq!(bytes[3], 0);
        let Ok(dir) = std::env::var("SKAVURSKA_PREVIEW") else {
            return;
        };
        let pixels: Vec<u8> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[b, g, r, a]| [r, g, b, a])
            .collect();
        let kind = image::ColorType::Rgba8;
        let file = format!("{dir}/{name}.png");
        image::save_buffer(file, &pixels, w as u32, h as u32, kind).unwrap();
    }

    unsafe fn until(&mut self, what: &str, f: impl Fn(&Self) -> bool) {
        let t = Instant::now();
        while !f(self) {
            assert!(t.elapsed().as_secs() < 12, "demorou: {what}");
            self.poll();
            self.frame_shown();
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn room_now(&self) -> &Session {
        self.session.as_ref().unwrap()
    }
}

unsafe fn window() -> App {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
    let style = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, WS_POPUP);
    let (class, title) = (w!("STATIC"), w!("Skavurska test"));
    let hwnd = CreateWindowExW(
        style.0, class, title, style.1, -6000, 0, 1280, 760, None, None, None, None,
    )
    .unwrap();
    App::new(hwnd, Stage::new(hwnd).unwrap())
}

unsafe fn fill(a: &mut App, name: &str, link: Option<&str>) {
    a.act(Tab(link.is_some()));
    for (i, t) in [name, "segredo", link.unwrap_or("")].iter().enumerate() {
        a.act(Input(i));
        a.fields[i] = Field::default();
        a.insert(t);
    }
}

fn portrait() -> Vec<u8> {
    let file = std::env::temp_dir().join(format!("skavurska-{}.png", std::process::id()));
    std::fs::write(&file, include_bytes!("../../web/mascote.png")).unwrap();
    let jpeg = crop::Crop::open(&file).unwrap().jpeg();
    std::fs::remove_file(&file).unwrap();
    println!("foto: {} bytes", jpeg.len());
    jpeg
}

fn game(secs: u32) -> Option<(std::process::Child, Source)> {
    let exe = std::env::var("SKAVURSKA_BENCH").ok()?;
    let child = std::process::Command::new(exe)
        .args([&secs.to_string(), "75"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let t = Instant::now();
    loop {
        let found = unsafe { source::list() }
            .into_iter()
            .find(|i| match i.source {
                Source::Window(w) => unsafe { source::owner(source::handle(w)) == child.id() },
                _ => false,
            });
        match found {
            Some(i) => return Some((child, i.source)),
            None => assert!(t.elapsed().as_secs() < 5, "o simulador não abriu"),
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn msn_wrap() {
    unsafe {
        let mut a = window();
        a.stage.resize(1280, 760).unwrap();
        let c = &a.stage.canvas;
        let message = crate::msn::Message::parse(&":)".repeat(30));
        let layout = c.message(&message, 310.);
        assert!(layout.height >= 72.);
        let mut count = 0;
        c.begin(1.);
        layout.draw(c, 0., 0., view::IVORY, |_, r| {
            assert!(r.x >= 0. && r.x + r.w <= 310.);
            count += 1;
        });
        c.end().unwrap();
        assert_eq!(count, 30);
        let hwnd = a.hwnd;
        drop(layout);
        drop(a);
        DestroyWindow(hwnd).unwrap();
        MFShutdown().unwrap();
        CoUninitialize();
    }
}

#[test]
fn whole_window() {
    unsafe {
        let mut a = window();
        a.photo("home");
        *a.update.found.lock().unwrap() = Some(Found::Ready("9.9.9".into()));
        a.photo("home-update");
        *a.update.found.lock().unwrap() = None;
        assert!(a.art.is_some());
        // Garante silêncio: aqui passa voz de mentira.
        a.player.mute.store(true, Relaxed);
        a.fields[NAME].text = "Luna".into();
        a.act(Profile);
        assert!(a.card.open && a.profile.as_ref().unwrap().name == "Luna" && !a.typing());
        a.photo("profile-new");
        a.act(Talk(true));
        assert!(a.card.binding);
        a.photo("profile-binding");
        a.key(VK_V);
        // Ajuste da foto: rodinha aproxima, arrastar move, Esc desiste.
        let file = std::env::temp_dir().join(format!("skavurska-a-{}.png", std::process::id()));
        std::fs::write(&file, include_bytes!("../../web/mascote.png")).unwrap();
        a.adjust_photo(crop::Crop::open(&file).unwrap());
        std::fs::remove_file(&file).unwrap();
        a.photo("crop");
        let old = a.profile.as_ref().unwrap().photo.clone();
        let spot = |a: &App, w: Act| a.hits.borrow().iter().find(|h| h.1 == w).unwrap().0;
        let r = spot(&a, Cut);
        for _ in 0..8 {
            assert!(a.crop_wheel(1));
        }
        a.mouse = (r.x + r.w / 2., r.y + r.h / 2.);
        assert!(a.crop_grab());
        a.mouse.1 += 90.;
        assert!(a.crop_move());
        a.card.hold = None;
        assert!(!a.crop_move());
        a.photo("crop-closer");
        a.escape();
        assert!(a.card.open && a.card.draft.is_none());
        assert!(a.profile.as_ref().unwrap().photo == old);
        a.act(Adjust);
        assert!(a.card.draft.is_none(), "sem foto escolhida, nada a ajustar");
        std::fs::write(&file, include_bytes!("../../web/mascote.png")).unwrap();
        a.adjust_photo(crop::Crop::open(&file).unwrap());
        std::fs::remove_file(&file).unwrap();
        a.crop_wheel(4);
        a.key(VK_RETURN);
        assert!(a.card.draft.is_none() && a.profile.as_ref().unwrap().photo != old);
        a.photo("profile-adjust");
        a.act(Adjust);
        assert!(a.card.draft.is_some(), "reabre a foto escolhida");
        a.escape();
        a.profile.as_mut().unwrap().photo = portrait();
        a.profile_changed();
        assert!(a.profile.as_ref().unwrap().key == VK_V.0 as u32 && !a.card.binding);
        a.photo("profile");
        a.act(Raw);
        assert!(a.profile.as_ref().unwrap().raw);
        a.photo("profile-raw");
        a.act(Raw);
        a.escape();
        assert!(!a.card.open);
        fill(&mut a, "Luna", Some("https://example.com/#x"));
        a.photo("join");
        a.act(Enter);
        assert!(a.session.is_none() && a.notice == "Convite inválido");
        fill(&mut a, "Luna", None);
        a.fields[PASS].text = "123".into();
        a.act(Enter);
        assert!(a.session.is_none() && a.focus == PASS);

        fill(&mut a, "Luna", None);
        a.act(Enter);
        a.until("endereço", |a| a.room_now().view.invite.is_some());
        let url = a.room_now().net.link().unwrap();
        let mut b = window();
        fill(&mut b, "Nico", Some(&url));
        b.act(Enter);
        b.until("entrar", |b| b.room_now().open_now());

        a.act(Emoji(2));
        a.act(Send);
        b.fields[MESSAGE].text = "salve".into();
        b.act(Send);
        a.until("resposta", |a| a.room_now().chat.lines.len() == 2);
        assert!(a.room_now().chat.news());
        let t = Instant::now();
        for _ in 0..60 {
            a.overlay_draw();
        }
        println!(
            "overlay: {:.2} ms por quadro",
            t.elapsed().as_secs_f32() * 1000. / 60.
        );
        a.overlay_photo("overlay-locked");
        a.overlay_edit(true);
        a.typed('o' as u16);
        a.overlay_photo("overlay-edit");
        assert!(a.fields[MESSAGE].text == "o");
        // As mesmas mensagens que o Windows manda para a janela.
        let (over, k) = (a.over.hwnd, GetDpiForWindow(a.over.hwnd) as f32 / 96.);
        let at = |x: f32, y: f32| LPARAM(((y * k) as isize) << 16 | (x * k) as isize);
        SendMessageW(over, WM_CHAR, Some(WPARAM('i' as usize)), None);
        assert!(a.fields[MESSAGE].text == "oi");
        let mut r = RECT::default();
        GetWindowRect(over, &mut r).unwrap();
        let grip = |x: f32, y: f32| {
            let p = LPARAM(
                (r.top as isize + (y * k) as isize) << 16
                    | (r.left as isize + (x * k) as isize) & 0xffff,
            );
            SendMessageW(over, WM_NCHITTEST, None, Some(p)).0 as u32
        };
        assert_eq!((grip(90., 30.), grip(2., 200.)), (HTCAPTION, HTLEFT));
        assert_eq!(grip(180., 300.), HTCLIENT);
        SetWindowPos(
            over,
            None,
            r.left,
            r.top,
            500,
            600,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
        a.overlay_draw();
        assert_eq!(a.over.pixels().1, (500, 600));
        // Clicar na figura do emoji abre o menu dele.
        let y = 600. / k - 60. + 20.;
        SendMessageW(over, WM_LBUTTONDOWN, None, Some(at(33., y)));
        SendMessageW(over, WM_LBUTTONUP, None, Some(at(33., y)));
        assert!(a.pop == Pop::Emoji);
        assert!(!IsWindowVisible(over).as_bool());
        // Esc fecha primeiro o menu, depois o modo de edição.
        a.overlay_key(VK_ESCAPE);
        assert!(a.over.edit && a.pop == Pop::None);
        a.overlay_key(VK_ESCAPE);
        assert!(!a.over.edit);
        a.fields[MESSAGE] = Field::default();
        thread::sleep(Duration::from_secs(1));
        a.act(People);
        a.photo("room");
        // Os dois entram na conversa por voz; a foto da Luna chega ao Nico.
        // Anônimo: o mesmo botão leva ao perfil, sem abrir o microfone.
        b.photo("voice-anonymous");
        b.act(Mic);
        assert!(b.card.open && b.profile.is_some() && b.room_now().voice() == net::OUT);
        b.photo("profile-room");
        b.escape();
        b.act(Mic);
        assert_eq!(b.room_now().voice(), net::TALKING);
        assert!(a.room_now().voice() == net::OUT);
        a.act(Voice);
        b.until("foto e voz", |b| {
            let p = &b.room_now().view.peers[0];
            p.voice == net::TALKING && p.photo.is_some()
        });
        a.until("voz do outro", |a| {
            a.room_now().view.peers[1].voice == net::TALKING
        });
        let speak = b.room_now().net.speech();
        for _ in 0..5 {
            speak(vec![0xfc; 3]);
        }
        a.until("alguém falando", |a| a.voices == 2);
        a.draw();
        let r = a
            .hits
            .borrow()
            .iter()
            .find(|h| h.1 == Volume(1 | SPEECH))
            .unwrap()
            .0;
        for (x, level) in [
            (r.x + r.w - 1., 2.),
            (r.x + r.w / 2. + 2., 1.),
            (r.x + r.w * 0.7, 1.5),
        ] {
            a.mouse = (x, r.y + r.h / 2.);
            assert!(a.grab());
            a.sliding = None;
            let now = a.volumes[&("Nico".to_string(), true)].level;
            assert!((now - level).abs() < 0.1, "{now} {level}");
        }
        a.photo("voice");
        b.act(Mic);
        a.until("mudo", |a| a.room_now().view.peers[1].voice == net::MUTED);
        b.profile_sync();
        b.people = true;
        b.photo("voice-guest");
        b.people = false;
        a.act(Voice);
        b.act(Voice);
        a.until("saiu da voz", |a| {
            a.room_now().view.peers[1].voice == net::OUT
        });
        a.people = false;
        a.act(Pop(Pop::Emoji));
        a.photo("emoji");
        a.act(Chat);
        a.photo("toasts");
        a.act(Chat);
        a.act(Share);
        assert!(!a.picker.as_ref().unwrap().items.is_empty());
        // Só as telas: a foto não pode mostrar as janelas da pessoa.
        a.picker
            .as_mut()
            .unwrap()
            .items
            .retain(|i| matches!(i.source, Source::Screen(_)));
        a.photo("picker");
        // Programas de mentira, pelo mesmo motivo.
        a.picker.as_mut().unwrap().programs = Some(
            [("chrome.exe", "Google Chrome"), ("jogo.exe", "Jogo")]
                .map(|(exe, name)| programs::Program {
                    exe: exe.into(),
                    name: name.into(),
                })
                .into(),
        );
        a.act(Silence(0));
        assert!(a.silent.lock().unwrap().contains("chrome.exe"));
        a.photo("programs");
        a.escape();
        a.photo("picker-silent");
        a.act(Cancel);

        // Queda da rede: o convidado volta sozinho, com a conversa.
        b.until("conversa", |b| b.room_now().chat.lines.len() == 2);
        b.session.as_mut().unwrap().view.status = Status::Failed(net::LOST);
        assert!(b.session.as_mut().unwrap().come_back(net::LOST));
        assert!(!b.room_now().open_now());
        b.photo("returning");
        b.until("voltar", |b| b.room_now().open_now());
        assert!(b.room_now().back.is_none() && b.room_now().chat.lines.len() == 2);
        assert!(!b.session.as_mut().unwrap().come_back("A sala fechou"));

        if let Some((mut load, src)) = game(14) {
            let mut d = window();
            fill(&mut d, "Bia", Some(&url));
            d.act(Enter);
            d.until("entrar", |d| d.room_now().open_now());
            for x in [&mut b, &mut d] {
                x.session.as_mut().unwrap().share(Some((src, false)));
            }
            a.until("dois no ar", |a| a.room_now().tiles().len() == 2);
            b.until("espelho", |b| {
                b.room_now().picture(b.room_now().view.me).is_some()
            });
            b.until("a do outro", |b| {
                b.room_now().videos.len() == 1 && b.room_now().tiles().len() == 2
            });
            b.photo("mine");
            a.until("duas imagens", |a| a.room_now().videos.len() == 2);
            a.until("contar", |a| a.room_now().fps > 0);
            a.act(Nerd);
            let t = Instant::now();
            a.until("medidas", |_| t.elapsed().as_millis() > 2500);
            a.photo("split");
            a.act(Nerd);
            // Arrasta a barra da Nico e silencia a Bia.
            a.draw();
            let find = |a: &App, w: Act| a.hits.borrow().iter().find(|h| h.1 == w).unwrap().0;
            let (nico, bia) = (b.room_now().view.me, d.room_now().view.me);
            let r = find(&a, Volume(nico));
            a.mouse = (r.x + r.w / 2., r.y + r.h / 2.);
            assert!(a.grab());
            a.sliding = None;
            a.act(Hush(bia));
            assert!(
                (a.volumes[&("Nico".to_string(), false)].level - 0.5).abs() < 0.02
                    && a.volumes[&("Bia".to_string(), false)].off
            );
            a.photo("volumes");
            a.act(Swap);
            a.act(Mode(2));
            a.until("pip", |a| a.room_now().videos.len() == 2);
            a.photo("pip");
            println!("duas transmissões, {} fps na tela", a.room_now().fps);
            a.act(Focus(1));
            a.session.as_mut().unwrap().suspend(true);
            assert!(a.room_now().videos.is_empty());
            a.session.as_mut().unwrap().suspend(false);
            a.until("retomar", |a| !a.room_now().videos.is_empty());
            let _ = load.kill();
            let _ = load.wait();
            d.act(Leave);
        }
        b.act(Leave);
        a.until("sair", |a| a.room_now().view.peers.len() == 1);
        a.act(Leave);
        assert!(a.session.is_none());
        for x in [a, b] {
            let h = x.hwnd;
            drop(x);
            DestroyWindow(h).unwrap();
        }
        net::shutdown();
    }
}

// Par de `web/browser.test.cjs`, que abre o Chrome como convidado.
#[test]
#[ignore = "precisa do Chrome; rode pelo web/browser.test.cjs"]
fn browser_guest() {
    unsafe {
        let mut a = window();
        a.player.mute.store(true, Relaxed);
        fill(&mut a, "Luna", None);
        a.act(Profile);
        a.profile.as_mut().unwrap().photo = portrait();
        a.act(Profile);
        a.act(Enter);
        a.act(Voice);
        a.until("endereço", |a| a.room_now().view.invite.is_some());
        println!("LINK {}", a.room_now().net.link().unwrap());
        a.until("navegador entrar", |a| a.room_now().view.peers.len() == 2);
        let (mut load, src) = game(14).expect("SKAVURSKA_BENCH");
        a.session.as_mut().unwrap().share(Some((src, false)));
        a.until("conversa", |a| !a.room_now().chat.lines.is_empty());
        a.until("voz e foto do navegador", |a| {
            a.voices & 2 != 0 && a.room_now().view.peers[1].photo.is_some()
        });
        a.until("imagem do navegador", |a| a.room_now().fps > 10);
        println!("DO NAVEGADOR {} fps", a.room_now().fps);
        a.photo("from-browser");
        a.until("navegador sair", |a| a.room_now().view.peers.len() == 1);
        let _ = load.kill();
        let _ = load.wait();
        net::shutdown();
    }
}
