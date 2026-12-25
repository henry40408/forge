use super::wire::{Answer, Parsed, Query, accept, parse_query};

pub const ID: u16 = 0x1234;
pub const UPSTREAM_ID: u16 = 0xbeef;
pub const RESPONSE: u16 = 0x8180;
pub const RD: u16 = 0x0100;
pub const AD: u16 = 0x0020;
pub const CD: u16 = 0x0010;
pub const A: u16 = 1;
pub const NS: u16 = 2;
pub const CNAME: u16 = 5;
pub const SOA: u16 = 6;
pub const AAAA: u16 = 28;
pub const OPT: u16 = 41;
pub const HTTPS: u16 = 65;
pub const IN: u16 = 1;

pub fn wire_name(text: &str) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in text.split('.').filter(|label| !label.is_empty()) {
        wire.push(label.len() as u8);
        wire.extend_from_slice(label.as_bytes());
    }
    wire.push(0);
    wire
}

pub fn question(name: &str, qtype: u16, qclass: u16) -> Vec<u8> {
    let mut bytes = wire_name(name);
    bytes.extend_from_slice(&qtype.to_be_bytes());
    bytes.extend_from_slice(&qclass.to_be_bytes());
    bytes
}

pub fn raw_record(owner: &[u8], rtype: u16, class: u16, ttl: u32, rdata: &[u8]) -> Vec<u8> {
    let mut bytes = owner.to_vec();
    bytes.extend_from_slice(&rtype.to_be_bytes());
    bytes.extend_from_slice(&class.to_be_bytes());
    bytes.extend_from_slice(&ttl.to_be_bytes());
    bytes.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    bytes.extend_from_slice(rdata);
    bytes
}

pub fn record(rtype: u16, ttl: u32, rdata: &[u8]) -> Vec<u8> {
    raw_record(&[0xc0, 0x0c], rtype, IN, ttl, rdata)
}

pub fn a_record(ttl: u32) -> Vec<u8> {
    record(A, ttl, &[192, 0, 2, 1])
}

pub fn soa_record(ttl: u32, minimum: u32) -> Vec<u8> {
    let mut rdata = wire_name("ns.example");
    rdata.extend(wire_name("admin.example"));
    for value in [1, 7200, 900, 1_209_600, minimum] {
        rdata.extend_from_slice(&u32::to_be_bytes(value));
    }
    record(SOA, ttl, &rdata)
}

pub fn opt_record(udp_size: u16, flags: u32, options: &[u8]) -> Vec<u8> {
    raw_record(&[0], OPT, udp_size, flags, options)
}

pub fn opt(udp_size: u16, dnssec_ok: bool) -> Vec<u8> {
    opt_record(udp_size, if dnssec_ok { 0x8000 } else { 0 }, &[])
}

#[derive(Clone, Default)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<Vec<u8>>,
    pub answers: Vec<Vec<u8>>,
    pub authority: Vec<Vec<u8>>,
    pub additional: Vec<Vec<u8>>,
}

impl Message {
    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [
            self.id,
            self.flags,
            self.questions.len() as u16,
            self.answers.len() as u16,
            self.authority.len() as u16,
            self.additional.len() as u16,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        for part in [
            &self.questions,
            &self.answers,
            &self.authority,
            &self.additional,
        ] {
            bytes.extend(part.concat());
        }
        bytes
    }
}

pub fn query_message(name: &str, qtype: u16) -> Message {
    Message {
        id: ID,
        flags: RD,
        questions: vec![question(name, qtype, IN)],
        ..Message::default()
    }
}

pub fn with_opt(mut message: Message, udp_size: u16, dnssec_ok: bool) -> Message {
    message.additional.push(opt(udp_size, dnssec_ok));
    message
}

pub fn parsed(message: &Message) -> Query {
    match parse_query(&message.bytes()) {
        Parsed::Query(query) => query,
        _ => panic!("not parsed as a query"),
    }
}

pub fn a_query(name: &str) -> Query {
    parsed(&query_message(name, A))
}

pub fn edns_query(name: &str) -> Query {
    parsed(&with_opt(query_message(name, A), 1232, false))
}

pub fn response_to(query: &Query) -> Message {
    Message {
        id: UPSTREAM_ID,
        flags: RESPONSE,
        questions: vec![query.question.clone()],
        ..Message::default()
    }
}

pub fn answer(query: &Query, message: &Message) -> Answer {
    accept(message.bytes(), query, UPSTREAM_ID).expect("reply not accepted")
}

#[derive(Debug)]
pub struct Record {
    pub rtype: u16,
    pub class: u16,
    pub ttl: u32,
    pub rdata: Vec<u8>,
    pub ttl_offset: usize,
}

#[derive(Debug)]
pub struct Decoded {
    pub id: u16,
    pub flags: u16,
    pub question: Vec<u8>,
    pub answers: Vec<Record>,
    pub authority: Vec<Record>,
    pub additional: Vec<Record>,
}

impl Decoded {
    pub fn rcode(&self) -> u16 {
        self.flags & 0x000f
    }

    pub fn is_response(&self) -> bool {
        self.flags & 0x8000 != 0
    }

    pub fn is_truncated(&self) -> bool {
        self.flags & 0x0200 != 0
    }

    pub fn opts(&self) -> Vec<&Record> {
        let all = self.answers.iter().chain(&self.authority);
        all.chain(&self.additional)
            .filter(|record| record.rtype == OPT)
            .collect()
    }
}

fn number(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn after_name(bytes: &[u8], mut at: usize) -> usize {
    loop {
        match bytes[at] {
            0 => return at + 1,
            length if length >= 0xc0 => return at + 2,
            length => at += 1 + usize::from(length),
        }
    }
}

fn records(bytes: &[u8], at: &mut usize, count: u16) -> Vec<Record> {
    (0..count)
        .map(|_| {
            let fixed = after_name(bytes, *at);
            let length = usize::from(number(bytes, fixed + 8));
            let ttl = bytes[fixed + 4..fixed + 8].try_into().unwrap();
            *at = fixed + 10 + length;
            Record {
                rtype: number(bytes, fixed),
                class: number(bytes, fixed + 2),
                ttl: u32::from_be_bytes(ttl),
                rdata: bytes[fixed + 10..*at].to_vec(),
                ttl_offset: fixed + 4,
            }
        })
        .collect()
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let mut at = 12;
    if number(bytes, 4) == 1 {
        at = after_name(bytes, at) + 4;
    }
    let question = bytes[12..at].to_vec();
    let answers = records(bytes, &mut at, number(bytes, 6));
    let authority = records(bytes, &mut at, number(bytes, 8));
    let additional = records(bytes, &mut at, number(bytes, 10));
    assert_eq!(at, bytes.len(), "bytes after the last record");
    Decoded {
        id: number(bytes, 0),
        flags: number(bytes, 2),
        question,
        answers,
        authority,
        additional,
    }
}

pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    pub fn bytes(&mut self, longest: usize) -> Vec<u8> {
        let length = self.below(longest);
        (0..length).map(|_| self.next() as u8).collect()
    }

    pub fn mutate(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut mutated = bytes.to_vec();
        for _ in 0..=self.below(4) {
            let at = self.below(mutated.len());
            mutated[at] = match self.below(3) {
                0 => 0xc0,
                1 => 0xff,
                _ => self.next() as u8,
            };
        }
        mutated
    }
}
