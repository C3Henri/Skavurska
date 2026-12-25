// A lista é compartilhada pelo seletor nativo e pelo navegador.
// Os atalhos continuam legíveis em clientes antigos.
macro_rules! faces {
    ($(($code:literal, $label:literal, $file:literal)),* $(,)?) => {
        &[$(($code, $label, include_bytes!(concat!("../assets/msn/", $file, ".png")) as &[u8])),*]
    };
}

pub const FACES: &[(&str, &str, &[u8])] = faces![
    (":)", "Sorriso", "smile"),
    (":D", "Risada", "open-mouthed-smile"),
    (";)", "Piscadinha", "winking-smile"),
    (":-O", "Surpresa", "surprised-smile"),
    (":P", "Língua de fora", "smile-with-tongue-out"),
    ("(H)", "De óculos", "hot-smile"),
    (":@", "Raiva", "angry-smile"),
    (":$", "Vergonha", "embarrassed-smile"),
    (":S", "Confusão", "confused-smile"),
    (":(", "Tristeza", "sad-smile"),
    (":'(", "Choro", "crying-face"),
    (":|", "Decepção", "disappointed-smile"),
    ("(6)", "Diabinho", "devil"),
    ("(A)", "Anjo", "angel"),
    ("(L)", "Coração", "red-heart"),
    ("(U)", "Coração partido", "broken-heart"),
    ("(M)", "Messenger", "messenger"),
    ("(@)", "Gato", "cat-face"),
    ("(&)", "Cachorro", "dog-face"),
    ("(S)", "Lua", "sleeping-half-moon"),
    ("(*)", "Estrela", "star"),
    ("(~)", "Filme", "filmstrip"),
    ("(8)", "Nota musical", "note"),
    ("(E)", "E-mail", "e-mail"),
    ("(F)", "Rosa", "red-rose"),
    ("(W)", "Rosa murcha", "wilted-rose"),
    ("(O)", "Relógio", "clock"),
    ("(K)", "Beijo", "red-lips"),
    ("(G)", "Presente", "gift-with-a-bow"),
    ("(^)", "Bolo de aniversário", "birthday-cake"),
    ("(P)", "Câmera", "camera"),
    ("(I)", "Lâmpada", "light-bulb"),
    ("(C)", "Café", "coffee-cup"),
    ("(T)", "Telefone", "telephone-receiver"),
    ("({)", "Abraço pela esquerda", "left-hug"),
    ("(})", "Abraço pela direita", "right-hug"),
    ("(B)", "Cerveja", "beer-mug"),
    ("(D)", "Martíni", "martini-glass"),
    ("(Z)", "Menino", "boy"),
    ("(X)", "Menina", "girl"),
    ("(Y)", "Gostei", "thumbs-up"),
    ("(N)", "Não gostei", "thumbs-down"),
    (":[", "Morcego", "vampire-bat"),
    ("(nnh)", "Cabra", "goat"),
    ("(#)", "Sol", "sun"),
    ("(R)", "Arco-íris", "rainbow"),
    (":-#", "Segredo", "dont-tell-anyone-smile"),
    ("8o|", "Dentes à mostra", "baring-teeth-smile"),
    ("8-|", "Nerd", "nerd-smile"),
    ("^o)", "Sarcasmo", "sarcastic-smile"),
    (":-*", "Sussurro", "secret-telling-smile"),
    ("+o(", "Enjoo", "sick-smile"),
    ("(sn)", "Caracol", "snail"),
    ("(tu)", "Tartaruga", "turtle"),
    ("(pl)", "Prato", "plate"),
    ("(||)", "Tigela", "bowl"),
    ("(pi)", "Pizza", "pizza"),
    ("(so)", "Futebol", "soccer-ball"),
    ("(au)", "Carro", "auto"),
    ("(ap)", "Avião", "airplane"),
    ("(um)", "Guarda-chuva", "umbrella"),
    ("(ip)", "Ilha", "island-with-a-palm-tree"),
    ("(co)", "Computador", "computer"),
    ("(mp)", "Celular", "mobile-phone"),
    ("(brb)", "Já volto", "be-right-back"),
    ("(st)", "Tempestade", "storm-cloud"),
    ("(h5)", "Toca aqui", "high-five"),
    ("(mo)", "Dinheiro", "money"),
    ("(bah)", "Ovelha negra", "black-sheep"),
    (":^)", "Não sei", "i-dont-know-smile"),
    ("*-)", "Pensando", "thinking-smile"),
    ("(li)", "Raio", "lightning"),
    ("<:o)", "Festa", "party-smile"),
    ("8-)", "Revirando os olhos", "eye-rolling-smile"),
    ("|-)", "Sono", "sleepy-smile"),
    ("('.')", "Coelho", "bunny"),
];

// O DirectWrite usa posições em UTF-16. O caractere Braille vazio reserva lugar sem virar espaço no fim de linha.
pub struct Message {
    pub text: String,
    pub icons: Vec<(u32, usize)>,
}

impl Message {
    pub fn parse(input: &str) -> Self {
        let mut text = String::with_capacity(input.len());
        let mut icons = Vec::new();
        let mut pos = 0;
        for mut word in input.split_inclusive(char::is_whitespace) {
            if word.contains("://") || word.starts_with("www.") {
                text.push_str(word);
                pos += word.encode_utf16().count() as u32;
                continue;
            }
            while let Some(ch) = word.chars().next() {
                if let Some(i) = FACES.iter().position(|f| word.starts_with(f.0)) {
                    icons.push((pos, i));
                    text.push('\u{2800}');
                    pos += 1;
                    word = &word[FACES[i].0.len()..];
                } else {
                    text.push(ch);
                    pos += ch.len_utf16() as u32;
                    word = &word[ch.len_utf8()..];
                }
            }
        }
        Self { text, icons }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msn_catalog() {
        assert_eq!(FACES.len(), 76);
        let mut animated = 0;
        for (i, &(code, _, bytes)) in FACES.iter().enumerate() {
            assert_eq!(Message::parse(code).icons, [(0, i)]);
            let clip = crate::gifs::emoticon(bytes).unwrap();
            animated += usize::from(clip.frames.len() > 1);
        }
        assert_eq!(animated, 10);
    }

    #[test]
    fn msn_mixed_text() {
        let m = Message::parse("🎮 oi:);) https://site.test/(L) www.x/:D :?");
        assert_eq!(m.icons, [(5, 0), (6, 2)]);
        assert!(m.text.ends_with(" https://site.test/(L) www.x/:D :?"));
    }
}
