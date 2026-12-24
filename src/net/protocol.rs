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

pub const TEXT: u8 = 0;
pub const GIF: u8 = 1;
// 2 e 3 já foram usados: versões antigas ainda podem mandá-los.
