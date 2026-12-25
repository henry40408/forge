use crate::dns::name::Name;
use crate::dns::resolve::{Dns, Source, Step, Transport};
use crate::dns::rules::{Keys, ListRules, Rules};
use crate::dns::upstream::Upstreams;
use crate::dns::upstream::address::Address;
use crate::lists::parse::{Action, Reach, Rule};
use crate::logs::{self, Entry, Message};
use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;

pub const A: u16 = 1;
pub const AAAA: u16 = 28;
pub const TXT: u16 = 16;
pub const OPT: u16 = 41;
pub const UPSTREAM_TTL: u32 = 300;

pub struct Question<'a> {
    pub id: u16,
    pub name: &'a str,
    pub qtype: u16,
    pub qclass: u16,
    pub udp_size: Option<u16>,
}

impl<'a> Question<'a> {
    pub fn a(name: &'a str) -> Self {
        Question {
            id: 0x1234,
            name,
            qtype: A,
            qclass: 1,
            udp_size: None,
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut packet = self.id.to_be_bytes().to_vec();
        let additional = u16::from(self.udp_size.is_some());
        for field in [0x0100, 1, 0, 0, additional] {
            packet.extend_from_slice(&field.to_be_bytes());
        }
        packet.extend(wire_name(self.name));
        packet.extend_from_slice(&self.qtype.to_be_bytes());
        packet.extend_from_slice(&self.qclass.to_be_bytes());
        if let Some(size) = self.udp_size {
            packet.extend(opt_record(size, 0, &[]));
        }
        packet
    }
}

pub fn wire_name(name: &str) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in name.split('.').filter(|label| !label.is_empty()) {
        wire.push(label.len() as u8);
        wire.extend_from_slice(label.as_bytes());
    }
    wire.push(0);
    wire
}

pub fn opt_record(udp_size: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut record = vec![0];
    record.extend_from_slice(&OPT.to_be_bytes());
    record.extend_from_slice(&udp_size.to_be_bytes());
    record.extend_from_slice(&ttl.to_be_bytes());
    record.extend_from_slice(&(data.len() as u16).to_be_bytes());
    record.extend_from_slice(data);
    record
}

#[derive(Debug)]
pub struct Record {
    pub rtype: u16,
    pub ttl: u32,
    pub data: Vec<u8>,
}

#[derive(Debug)]
pub struct Reply {
    pub id: u16,
    pub flags: u16,
    pub question: Vec<u8>,
    pub answers: Vec<Record>,
    pub additional: Vec<Record>,
}

impl Reply {
    pub fn rcode(&self) -> u8 {
        (self.flags & 0x000f) as u8
    }

    pub fn truncated(&self) -> bool {
        self.flags & 0x0200 != 0
    }

    pub fn opts(&self) -> Vec<&Record> {
        self.additional.iter().filter(|r| r.rtype == OPT).collect()
    }
}

fn number(packet: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([packet[at], packet[at + 1]])
}

fn name_end(packet: &[u8], mut at: usize) -> usize {
    loop {
        match packet[at] {
            0 => return at + 1,
            length if length >= 0xc0 => return at + 2,
            length => at += usize::from(length) + 1,
        }
    }
}

fn records(packet: &[u8], at: &mut usize, count: u16) -> Vec<Record> {
    (0..count)
        .map(|_| {
            let head = name_end(packet, *at);
            let length = usize::from(number(packet, head + 8));
            let ttl = u32::from_be_bytes(packet[head + 4..head + 8].try_into().unwrap());
            let record = Record {
                rtype: number(packet, head),
                ttl,
                data: packet[head + 10..head + 10 + length].to_vec(),
            };
            *at = head + 10 + length;
            record
        })
        .collect()
}

pub fn read_reply(packet: &[u8]) -> Reply {
    assert!(packet.len() >= 12, "short reply: {packet:?}");
    let mut at = 12;
    let start = at;
    for _ in 0..number(packet, 4) {
        at = name_end(packet, at) + 4;
    }
    let question = packet[start..at].to_vec();
    let answers = records(packet, &mut at, number(packet, 6));
    records(packet, &mut at, number(packet, 8));
    let additional = records(packet, &mut at, number(packet, 10));
    Reply {
        id: number(packet, 0),
        flags: number(packet, 2),
        question,
        answers,
        additional,
    }
}

pub fn address_answer(query: &[u8], count: u8) -> Vec<u8> {
    let question_end = name_end(query, 12) + 4;
    let mut reply = query[..2].to_vec();
    for field in [0x8180, 1, u16::from(count), 0, 1] {
        reply.extend_from_slice(&u16::to_be_bytes(field));
    }
    reply.extend_from_slice(&query[12..question_end]);
    for host in 0..count {
        reply.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1]);
        reply.extend_from_slice(&UPSTREAM_TTL.to_be_bytes());
        reply.extend_from_slice(&[0, 4, 192, 0, 2, host]);
    }
    reply.extend(opt_record(1232, 0, &[]));
    reply
}

pub struct FakeUpstream {
    pub address: SocketAddr,
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl FakeUpstream {
    pub fn answering(count: u8) -> Self {
        Self::start(Some(count))
    }

    pub fn silent() -> Self {
        Self::start(None)
    }

    fn start(answers: Option<u8>) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while let Ok((length, peer)) = socket.recv_from(&mut buffer) {
                let query = buffer[..length].to_vec();
                log.lock().unwrap().push(query.clone());
                if let Some(count) = answers {
                    let _ = socket.send_to(&address_answer(&query, count), peer);
                }
            }
        });
        FakeUpstream { address, seen }
    }

    pub fn queries_for(&self, name: &str) -> Vec<Vec<u8>> {
        let wanted = wire_name(name);
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|query| {
                query
                    .get(12..12 + wanted.len())
                    .is_some_and(|found| found.eq_ignore_ascii_case(&wanted))
            })
            .cloned()
            .collect()
    }
}

pub fn name(text: &str) -> Name {
    Name::from_text(text).unwrap()
}

pub fn blocking_rules(own: &[(&str, Action)], lists: &[(&str, &str)]) -> Rules {
    let own: Vec<(Name, Action)> = own.iter().map(|(n, a)| (name(n), *a)).collect();
    let mut rules = Rules::new(Keys::default()).with_own(&own);
    for (id, (list, domain)) in (1..).zip(lists) {
        let rule = Rule {
            name: name(domain),
            reach: Reach::Subtree,
            action: Action::Block,
        };
        let built = ListRules::build(rules.keys(), id, list, &[rule]);
        rules = rules.with_list(built);
    }
    rules
}

pub struct Resolver {
    pub dns: Arc<Dns>,
    pub log: Receiver<Message>,
}

impl Resolver {
    pub fn new(runtime: Handle, rules: Rules, upstreams: &[SocketAddr]) -> Self {
        Self::with_capacity(runtime, rules, upstreams, logs::CAPACITY)
    }

    pub fn with_capacity(
        runtime: Handle,
        rules: Rules,
        upstreams: &[SocketAddr],
        capacity: usize,
    ) -> Self {
        let addresses = upstreams.iter().map(|a| Address::Plain(*a)).collect();
        let (queue, log) = logs::queue(capacity);
        let dns = Dns::new(rules, Upstreams::new(runtime, addresses), queue);
        Resolver {
            dns: Arc::new(dns),
            log,
        }
    }

    pub async fn resolve(&self, packet: &[u8], transport: Transport) -> Option<Vec<u8>> {
        let source = Source::Unregistered("192.168.1.20".parse().unwrap());
        match self.dns.start(packet, source, transport) {
            Step::Done(reply) => reply,
            Step::AskUpstream(pending) => {
                let finish = Arc::clone(&self.dns).finish(pending);
                let limit = Duration::from_secs(10);
                Some(tokio::time::timeout(limit, finish).await.unwrap())
            }
        }
    }

    pub async fn ask(&self, question: &Question<'_>) -> Reply {
        let reply = self.resolve(&question.bytes(), Transport::Udp).await;
        read_reply(&reply.expect("a reply"))
    }

    pub fn entries(&self) -> Vec<Entry> {
        std::iter::from_fn(|| self.log.try_recv().ok())
            .filter_map(|message| match message {
                Message::Entry(entry) => Some(entry),
                _ => None,
            })
            .collect()
    }
}
