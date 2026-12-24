use super::link::{answer_as_host, Link};
use super::protocol::{packet, GUESTS, VERSION};
use super::ticket;
use super::wire::Wire;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_WRONG: u32 = 10;
const MAX_PENDING: usize = 16;
const STALE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
struct Invite {
    id: [u8; 8],
    key: [u8; 32],
    wrong: u32,
}

pub(super) struct Pending {
    hello: Vec<u8>,
    reply: Vec<u8>,
    pub(super) link: Link,
    at: Instant,
}

#[derive(Default)]
pub(super) struct Door {
    invite: Option<Invite>,
    pending: HashMap<u32, Pending>,
    tries: Option<(u32, Instant)>,
}

impl Door {
    pub(super) fn token(&mut self) -> String {
        let i = match self.invite {
            Some(i) if i.wrong < MAX_WRONG => i,
            _ => *self.invite.insert(Invite {
                id: ticket::random(),
                key: ticket::random(),
                wrong: 0,
            }),
        };
        ticket::text(&[&i.id[..], &i.key[..]].concat())
    }

    // Sem convite válido a sala nem responde: parece uma porta fechada.
    pub(super) fn hello(&mut self, password: &str, from: &Arc<Wire>, pkt: &[u8]) {
        if pkt[1] != VERSION {
            return;
        }
        self.pending
            .retain(|_, p| p.at.elapsed() < Duration::from_secs(6));
        if let Some(p) = self.pending.values().find(|p| p.hello == pkt) {
            from.send(p.reply.clone());
            return;
        }
        let Some(invite) = self
            .invite
            .filter(|i| i.id == pkt[35..43] && i.wrong < MAX_WRONG)
        else {
            return;
        };
        self.tries = self
            .tries
            .filter(|t| t.1.elapsed() < Duration::from_secs(60));
        let tries = self.tries.get_or_insert((0, Instant::now()));
        if tries.0 >= 8 || self.pending.len() >= MAX_PENDING {
            return;
        }
        tries.0 += 1;
        let (handshake, msg) = answer_as_host(password, &invite.key);
        let Ok(secret) = handshake.finish(&pkt[2..35]) else {
            return;
        };
        let session = u32::from_be_bytes([msg[1], msg[2], msg[3], msg[4]]);
        let reply = [&[packet::REPLY][..], &msg].concat();
        from.send(reply.clone());
        self.pending.insert(
            session,
            Pending {
                hello: pkt.to_vec(),
                reply,
                link: Link::new(from.clone(), session, &secret, true),
                at: Instant::now(),
            },
        );
    }

    pub(super) fn take(&mut self, session: u32) -> Option<Pending> {
        self.pending.remove(&session)
    }

    pub(super) fn wrong(&mut self) {
        if let Some(i) = &mut self.invite {
            i.wrong += 1;
        }
    }

    pub(super) fn welcomed(&mut self) {
        self.tries = None;
    }
}

// Primeiro uma vaga sem ninguém. Só com a sala cheia vale a de quem sumiu.
pub(super) fn seat(links: &[(u8, Duration)]) -> Option<u8> {
    (1..=GUESTS)
        .find(|s| links.iter().all(|l| l.0 != *s))
        .or_else(|| {
            links
                .iter()
                .filter(|l| l.1 >= STALE)
                .max_by_key(|l| l.1)
                .map(|l| l.0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_seat_comes_before_a_stalled_guest() {
        let s = Duration::from_secs;
        assert_eq!(seat(&[]), Some(1));
        assert_eq!(seat(&[(1, s(6))]), Some(2));
        assert_eq!(seat(&[(1, s(0)), (2, s(0)), (3, s(0))]), None);
        assert_eq!(seat(&[(1, s(5)), (2, s(7)), (3, s(0))]), Some(2));
        assert_eq!(seat(&[(1, s(2)), (2, s(3)), (3, s(0))]), None);
    }

    #[test]
    fn invite_changes_after_too_many_wrong_passwords() {
        let mut door = Door::default();
        let first = door.token();
        for _ in 0..MAX_WRONG {
            assert_eq!(door.token(), first);
            door.wrong();
        }
        assert_ne!(door.token(), first);
    }
}
