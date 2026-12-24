// Muda quando versões diferentes deixam de se entender.
pub const VERSION: u8 = 4;

pub mod packet {
    pub const HELLO: u8 = 1;
    pub const REPLY: u8 = 2;
    pub const DATA: u8 = 3;
    pub const REFUSED: u8 = 4;
}

pub mod message {
    pub const PING: u8 = 0;
    pub const VIDEO: u8 = 1;
    pub const RESEND: u8 = 2;
    pub const KEY: u8 = 3;
    pub const BYE: u8 = 4;
    pub const ADDRESSES: u8 = 5;
    pub const KNOCK: u8 = 6;
    pub const SOUND: u8 = 7;
    pub const CHAT: u8 = 8;
    pub const SEARCH: u8 = 9;
    // [pessoa][voz][foto em JPEG]
    pub const CARD: u8 = 10;
    // Igual ao som da tela: [pessoa][número 4][tamanho 2][agora][anterior]
    pub const VOICE: u8 = 11;
}

// Vídeo em cada pacote: cabe em qualquer rota sem ser partido no caminho.
pub const CHUNK: usize = 1150;
// [tipo][transmissão][quadro 4][parte 2][partes 2][chave][instante 4]
pub const HEAD: usize = 15;
pub const MAX_CHUNKS: usize = 4000;

pub const GUESTS: u8 = 3;
pub const NOBODY: u8 = 255;
pub const MULTI: u8 = 128;

pub fn sees(watching: u8, id: u8) -> bool {
    watching != NOBODY && (watching & MULTI != 0 || watching == id)
}

// Estado da voz de cada pessoa.
pub const OUT: u8 = 0;
pub const TALKING: u8 = 1;
pub const MUTED: u8 = 2;
pub const PHOTO: usize = 8_000;

pub const TEXT: u8 = 0;
pub const GIF: u8 = 1;
// 2 e 3 já foram usados: versões antigas ainda podem mandá-los.
