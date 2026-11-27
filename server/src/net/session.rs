use std::collections::HashMap;
use std::net::SocketAddr;

use super::crypto::{SESSION_KEY_LEN, random_session_id};

#[derive(Debug, Clone)]
pub struct Session {
    pub id: u64,
    pub key: [u8; SESSION_KEY_LEN],
    pub peer: SocketAddr,
    pub last_packet_number: u64,
}

impl Session {
    pub fn accepts_packet_number(&self, packet_number: u64) -> bool {
        packet_number > self.last_packet_number
    }
}

#[derive(Default)]
pub struct SessionStore {
    sessions: HashMap<u64, Session>,
}

impl SessionStore {
    pub fn create(&mut self, peer: SocketAddr, key: [u8; SESSION_KEY_LEN]) -> Session {
        let id = self.next_free_id();
        let session = Session {
            id,
            key,
            peer,
            last_packet_number: 0,
        };
        self.sessions.insert(id, session.clone());
        session
    }

    pub fn get(&self, session_id: u64) -> Option<&Session> {
        self.sessions.get(&session_id)
    }

    pub fn get_mut(&mut self, session_id: u64) -> Option<&mut Session> {
        self.sessions.get_mut(&session_id)
    }

    fn next_free_id(&self) -> u64 {
        loop {
            let id = random_session_id();
            if !self.sessions.contains_key(&id) {
                return id;
            }
        }
    }
}
