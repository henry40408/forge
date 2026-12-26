use super::name::Name;
use std::ops::Range;

pub const TYPE_A: u16 = 1;
pub const TYPE_AAAA: u16 = 28;
pub const CLASS_IN: u16 = 1;
pub const NOERROR: u8 = 0;
pub const FORMERR: u8 = 1;
pub const SERVFAIL: u8 = 2;
pub const NXDOMAIN: u8 = 3;
pub const NOTIMP: u8 = 4;
pub const REFUSED: u8 = 5;
pub const BLOCKED_TTL: u32 = 10;
pub const MAX_QUERY: usize = 4096;

const TYPE_NS: u16 = 2;
const TYPE_SOA: u16 = 6;
const TYPE_OPT: u16 = 41;
const TYPE_ANY: u16 = 255;
const BADVERS: u8 = 16;

const FLAG_RESPONSE: u16 = 0x8000;
const FLAG_OPCODE: u16 = 0x7800;
const FLAG_TRUNCATED: u16 = 0x0200;
const FLAG_RECURSION_DESIRED: u16 = 0x0100;
const FLAG_RECURSION_AVAILABLE: u16 = 0x0080;
const FLAG_AUTHENTIC_DATA: u16 = 0x0020;
const FLAG_CHECKING_DISABLED: u16 = 0x0010;
const FLAG_RCODE: u16 = 0x000f;
const DNSSEC_OK: u16 = 0x8000;

const HEADER: usize = 12;
const RECORD_FIXED: usize = 10;
const OPT_LENGTH: usize = 11;
const SOA_MINIMUM_RDATA: usize = 22;
const MAX_LABEL: usize = 63;
const MAX_NAME: usize = 255;
const MAX_REPLY: usize = 65_535;
const UDP_PLAIN_SIZE: u16 = 512;
const UDP_EDNS_SIZE: u16 = 1232;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edns {
    pub udp_size: u16,
    pub dnssec_ok: bool,
}

#[derive(Clone, Debug)]
pub struct Query {
    pub id: u16,
    pub recursion_desired: bool,
    pub authentic_data: bool,
    pub checking_disabled: bool,
    pub question: Vec<u8>,
    pub name: Name,
    pub qtype: u16,
    pub qclass: u16,
    pub edns: Option<Edns>,
}

pub enum Parsed {
    Query(Query),
    Reply(Vec<u8>),
    Ignore,
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub message: Vec<u8>,
    pub ttl_offsets: Vec<usize>,
    pub opt_offset: Option<usize>,
    pub rcode: u8,
    pub truncated: bool,
    pub lifetime: Option<u32>,
}

#[derive(Clone, Copy)]
struct Header {
    id: u16,
    flags: u16,
    questions: u16,
    answers: u16,
    authorities: u16,
    additionals: u16,
}

impl Header {
    fn read(message: &[u8]) -> Option<Header> {
        Some(Header {
            id: read_u16(message, 0)?,
            flags: read_u16(message, 2)?,
            questions: read_u16(message, 4)?,
            answers: read_u16(message, 6)?,
            authorities: read_u16(message, 8)?,
            additionals: read_u16(message, 10)?,
        })
    }

    fn bytes(self) -> Vec<u8> {
        [
            self.id,
            self.flags,
            self.questions,
            self.answers,
            self.authorities,
            self.additionals,
        ]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Answer,
    Authority,
    Additional,
}

struct Record {
    section: Section,
    start: usize,
    rtype: u16,
    class: u16,
    ttl_at: usize,
    ttl: u32,
    rdata: Range<usize>,
}

struct Records {
    list: Vec<Record>,
    end: usize,
}

fn read_u16(message: &[u8], at: usize) -> Option<u16> {
    let bytes = message.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn read_u32(message: &[u8], at: usize) -> Option<u32> {
    let bytes = message.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn write_u16(message: &mut [u8], at: usize, value: u16) {
    if let Some(bytes) = message.get_mut(at..at + 2) {
        bytes.copy_from_slice(&value.to_be_bytes());
    }
}

fn plain_name_end(message: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    loop {
        let length = usize::from(*message.get(at)?);
        if length > MAX_LABEL || at - start + length + 1 > MAX_NAME {
            return None;
        }
        at += length + 1;
        if length == 0 {
            return Some(at);
        }
    }
}

fn skip_name(message: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    loop {
        let length = *message.get(at)?;
        match length & 0xc0 {
            0x00 if length == 0 => return Some(at + 1),
            0x00 => at += usize::from(length) + 1,
            0xc0 => return message.get(at + 1).map(|_| at + 2),
            _ => return None,
        }
    }
}

fn read_record(message: &[u8], start: usize, section: Section) -> Option<Record> {
    let fixed = skip_name(message, start)?;
    let data = fixed + RECORD_FIXED;
    let length = usize::from(read_u16(message, fixed + 8)?);
    message.get(data..data + length)?;
    Some(Record {
        section,
        start,
        rtype: read_u16(message, fixed)?,
        class: read_u16(message, fixed + 2)?,
        ttl_at: fixed + 4,
        ttl: read_u32(message, fixed + 4)?,
        rdata: data..data + length,
    })
}

fn walk_records(message: &[u8], start: usize, header: Header) -> Option<Records> {
    let sections = [
        (Section::Answer, header.answers),
        (Section::Authority, header.authorities),
        (Section::Additional, header.additionals),
    ];
    let mut records = Records {
        list: Vec::new(),
        end: start,
    };
    for (section, count) in sections {
        for _ in 0..count {
            let record = read_record(message, records.end, section)?;
            records.end = record.rdata.end;
            records.list.push(record);
        }
    }
    Some(records)
}

fn single_opt(records: &[Record]) -> Option<Option<&Record>> {
    let mut found = records.iter().filter(|record| record.rtype == TYPE_OPT);
    let opt = found.next();
    if found.next().is_some() || opt.is_some_and(|opt| opt.section != Section::Additional) {
        return None;
    }
    Some(opt)
}

pub fn parse_query(packet: &[u8]) -> Parsed {
    if packet.len() > MAX_QUERY {
        return Parsed::Ignore;
    }
    let Some(header) = Header::read(packet) else {
        return Parsed::Ignore;
    };
    if header.flags & FLAG_RESPONSE != 0 {
        return Parsed::Ignore;
    }
    if header.flags & FLAG_OPCODE != 0 {
        return Parsed::Reply(header_only(header, NOTIMP));
    }
    match read_query(packet, header) {
        Some((query, version)) if version > 0 => Parsed::Reply(without_records(&query, BADVERS)),
        Some((query, _)) => Parsed::Query(query),
        None => Parsed::Reply(header_only(header, FORMERR)),
    }
}

fn header_only(query: Header, rcode: u8) -> Vec<u8> {
    let copied = query.flags & (FLAG_OPCODE | FLAG_RECURSION_DESIRED);
    Header {
        id: query.id,
        flags: FLAG_RESPONSE | FLAG_RECURSION_AVAILABLE | copied | u16::from(rcode),
        questions: 0,
        answers: 0,
        authorities: 0,
        additionals: 0,
    }
    .bytes()
}

fn read_query(packet: &[u8], header: Header) -> Option<(Query, u8)> {
    if header.questions != 1 {
        return None;
    }
    let name_end = plain_name_end(packet, HEADER)?;
    let question_end = name_end + 4;
    let records = walk_records(packet, question_end, header)?;
    let opt = match single_opt(&records.list)? {
        Some(record) => Some(read_opt(packet, record)?),
        None => None,
    };
    let query = Query {
        id: header.id,
        recursion_desired: header.flags & FLAG_RECURSION_DESIRED != 0,
        authentic_data: header.flags & FLAG_AUTHENTIC_DATA != 0,
        checking_disabled: header.flags & FLAG_CHECKING_DISABLED != 0,
        question: packet.get(HEADER..question_end)?.to_vec(),
        name: Name::from_wire(packet.get(HEADER..name_end)?)?,
        qtype: read_u16(packet, name_end)?,
        qclass: read_u16(packet, name_end + 2)?,
        edns: opt.map(|(edns, _)| edns),
    };
    Some((query, opt.map_or(0, |(_, version)| version)))
}

fn read_opt(message: &[u8], record: &Record) -> Option<(Edns, u8)> {
    if *message.get(record.start)? != 0 || !options_fit(message.get(record.rdata.clone())?) {
        return None;
    }
    let [_, version, flags, _] = record.ttl.to_be_bytes();
    let edns = Edns {
        udp_size: record.class,
        dnssec_ok: u16::from(flags) << 8 & DNSSEC_OK != 0,
    };
    Some((edns, version))
}

fn options_fit(mut options: &[u8]) -> bool {
    while !options.is_empty() {
        let Some(length) = read_u16(options, 2) else {
            return false;
        };
        let Some(rest) = options.get(4 + usize::from(length)..) else {
            return false;
        };
        options = rest;
    }
    true
}

fn own_opt(dnssec_ok: bool, extended_rcode: u8) -> [u8; OPT_LENGTH] {
    let [type_high, type_low] = TYPE_OPT.to_be_bytes();
    let [size_high, size_low] = UDP_EDNS_SIZE.to_be_bytes();
    let [flags_high, flags_low] = if dnssec_ok { DNSSEC_OK } else { 0 }.to_be_bytes();
    [
        0,
        type_high,
        type_low,
        size_high,
        size_low,
        extended_rcode,
        0,
        flags_high,
        flags_low,
        0,
        0,
    ]
}

pub fn upstream_query(query: &Query, id: u16) -> Vec<u8> {
    let checking = if query.checking_disabled {
        FLAG_CHECKING_DISABLED
    } else {
        0
    };
    let mut message = Header {
        id,
        flags: FLAG_RECURSION_DESIRED | FLAG_AUTHENTIC_DATA | checking,
        questions: 1,
        answers: 0,
        authorities: 0,
        additionals: 1,
    }
    .bytes();
    message.extend_from_slice(&query.question);
    message.extend(own_opt(query.edns.is_some_and(|edns| edns.dnssec_ok), 0));
    message
}

pub fn probe_query(id: u16) -> Query {
    let mut question = vec![0];
    question.extend(TYPE_NS.to_be_bytes());
    question.extend(CLASS_IN.to_be_bytes());
    Query {
        id,
        recursion_desired: true,
        authentic_data: false,
        checking_disabled: false,
        question,
        name: Name::from_wire(&[0]).expect("the root is a valid name"),
        qtype: TYPE_NS,
        qclass: CLASS_IN,
        edns: None,
    }
}

pub fn accept(mut message: Vec<u8>, query: &Query, id: u16) -> Option<Answer> {
    if message.len() > MAX_REPLY {
        return None;
    }
    let header = Header::read(&message)?;
    let is_our_reply = header.id == id
        && header.flags & FLAG_RESPONSE != 0
        && header.flags & FLAG_OPCODE == 0
        && header.questions == 1;
    if !is_our_reply || !asks_the_same(&message, query) {
        return None;
    }
    let truncated = header.flags & FLAG_TRUNCATED != 0;
    let question_end = HEADER + query.question.len();
    let Some(records) = walk_records(&message, question_end, header) else {
        return truncated.then(|| cut_after_question(message, question_end, header));
    };
    let opt = single_opt(&records.list)?;
    let extended_rcode = opt.map_or(0, |opt| opt.ttl.to_be_bytes()[0]);
    let rcode = full_rcode(extended_rcode, header.flags);
    let cacheable = !truncated && matches!(rcode, NOERROR | NXDOMAIN);
    let lifetime = cacheable
        .then(|| lifetime(&message, &records.list, query.qtype, rcode))
        .flatten();
    let opt_offset = opt.map(|opt| opt.start);
    let ttl_offsets = records
        .list
        .iter()
        .filter(|record| record.rtype != TYPE_OPT)
        .map(|record| record.ttl_at)
        .collect();
    message.truncate(records.end);
    Some(Answer {
        message,
        ttl_offsets,
        opt_offset,
        rcode,
        truncated,
        lifetime,
    })
}

fn cut_after_question(mut message: Vec<u8>, question_end: usize, header: Header) -> Answer {
    message.truncate(question_end);
    message[6..HEADER].fill(0);
    Answer {
        message,
        ttl_offsets: Vec::new(),
        opt_offset: None,
        rcode: full_rcode(0, header.flags),
        truncated: true,
        lifetime: None,
    }
}

fn full_rcode(extended: u8, flags: u16) -> u8 {
    let full = u16::from(extended) << 4 | flags & FLAG_RCODE;
    u8::try_from(full).unwrap_or(SERVFAIL)
}

fn asks_the_same(message: &[u8], query: &Query) -> bool {
    let Some(question) = message.get(HEADER..HEADER + query.question.len()) else {
        return false;
    };
    let Some(name_length) = query.question.len().checked_sub(4) else {
        return false;
    };
    let (name, kind) = question.split_at(name_length);
    let (asked_name, asked_kind) = query.question.split_at(name_length);
    name.eq_ignore_ascii_case(asked_name) && kind == asked_kind
}

fn usable_ttl(ttl: u32) -> u32 {
    if ttl > i32::MAX as u32 { 0 } else { ttl }
}

fn lifetime(message: &[u8], records: &[Record], qtype: u16, rcode: u8) -> Option<u32> {
    let lowest_ttl = records
        .iter()
        .filter(|record| record.rtype != TYPE_OPT)
        .map(|record| usable_ttl(record.ttl))
        .min()?;
    let soa_minimum = records
        .iter()
        .filter(|record| record.section == Section::Authority && record.rtype == TYPE_SOA)
        .filter_map(|record| soa_minimum(message, record))
        .min();
    let answered = records.iter().any(|record| {
        record.section == Section::Answer && (record.rtype == qtype || qtype == TYPE_ANY)
    });
    let negative = rcode == NXDOMAIN || !answered;
    if negative && soa_minimum.is_none() {
        return None;
    }
    let lifetime = soa_minimum.map_or(lowest_ttl, |minimum| lowest_ttl.min(minimum));
    (lifetime > 0).then_some(lifetime)
}

fn soa_minimum(message: &[u8], record: &Record) -> Option<u32> {
    if record.rdata.len() < SOA_MINIMUM_RDATA {
        return None;
    }
    read_u32(message, record.rdata.end - 4).map(usable_ttl)
}

pub fn reply(query: &Query, answer: &Answer, age: u32) -> Vec<u8> {
    let mut message = answer.message.clone();
    write_u16(&mut message, 0, query.id);
    copy_question(&mut message, query);
    copy_recursion_desired(&mut message, query);
    drop_unwanted_authentic_data(&mut message, query);
    age_ttls(&mut message, &answer.ttl_offsets, age);
    match (query.edns, answer.opt_offset) {
        (None, Some(opt_offset)) => cut_opt(&mut message, answer, opt_offset),
        (Some(edns), None) if message.len() + OPT_LENGTH > MAX_REPLY => {
            return truncated(query, answer.rcode, edns);
        }
        (Some(edns), None) => append_opt(&mut message, edns),
        _ => {}
    }
    message
}

fn copy_question(message: &mut [u8], query: &Query) {
    if let Some(question) = message.get_mut(HEADER..HEADER + query.question.len()) {
        question.copy_from_slice(&query.question);
    }
}

fn copy_recursion_desired(message: &mut [u8], query: &Query) {
    let Some(flags) = read_u16(message, 2) else {
        return;
    };
    let wanted = if query.recursion_desired {
        FLAG_RECURSION_DESIRED
    } else {
        0
    };
    write_u16(message, 2, flags & !FLAG_RECURSION_DESIRED | wanted);
}

fn drop_unwanted_authentic_data(message: &mut [u8], query: &Query) {
    let wanted = query.authentic_data || query.edns.is_some_and(|edns| edns.dnssec_ok);
    let Some(flags) = read_u16(message, 2).filter(|_| !wanted) else {
        return;
    };
    write_u16(message, 2, flags & !FLAG_AUTHENTIC_DATA);
}

fn age_ttls(message: &mut [u8], offsets: &[usize], age: u32) {
    for &at in offsets {
        let Some(ttl) = read_u32(message, at) else {
            continue;
        };
        let left = usable_ttl(ttl).saturating_sub(age);
        if let Some(bytes) = message.get_mut(at..at + 4) {
            bytes.copy_from_slice(&left.to_be_bytes());
        }
    }
}

fn cut_opt(message: &mut Vec<u8>, answer: &Answer, opt_offset: usize) {
    let later = answer
        .ttl_offsets
        .iter()
        .filter(|&&at| at > opt_offset)
        .count();
    let additionals = read_u16(message, 10).unwrap_or(0);
    let removed = u16::try_from(later + 1).unwrap_or(u16::MAX);
    write_u16(message, 10, additionals.saturating_sub(removed));
    message.truncate(opt_offset);
    if answer.rcode > FLAG_RCODE as u8 {
        let flags = read_u16(message, 2).unwrap_or(0);
        write_u16(message, 2, flags & !FLAG_RCODE | u16::from(SERVFAIL));
    }
}

fn append_opt(message: &mut Vec<u8>, edns: Edns) {
    let additionals = read_u16(message, 10).unwrap_or(0);
    write_u16(message, 10, additionals.saturating_add(1));
    message.extend(own_opt(edns.dnssec_ok, 0));
}

fn response_flags(query: &Query, rcode: u8) -> u16 {
    let mut flags = FLAG_RESPONSE | FLAG_RECURSION_AVAILABLE | u16::from(rcode) & FLAG_RCODE;
    if query.recursion_desired {
        flags |= FLAG_RECURSION_DESIRED;
    }
    if query.checking_disabled {
        flags |= FLAG_CHECKING_DISABLED;
    }
    flags
}

fn response(query: &Query, flags: u16, records: &[u8]) -> Vec<u8> {
    let mut message = Header {
        id: query.id,
        flags,
        questions: 1,
        answers: u16::from(!records.is_empty()),
        authorities: 0,
        additionals: 0,
    }
    .bytes();
    message.extend_from_slice(&query.question);
    message.extend_from_slice(records);
    message
}

pub fn blocked(query: &Query) -> Vec<u8> {
    let record = match query.qtype {
        TYPE_A => blocked_record(query.qtype, &[0; 4]),
        TYPE_AAAA => blocked_record(query.qtype, &[0; 16]),
        _ => Vec::new(),
    };
    let mut message = response(query, response_flags(query, NOERROR), &record);
    if let Some(edns) = query.edns {
        append_opt(&mut message, edns);
    }
    message
}

fn blocked_record(rtype: u16, address: &[u8]) -> Vec<u8> {
    let mut record = vec![0xc0, HEADER as u8];
    record.extend(rtype.to_be_bytes());
    record.extend(CLASS_IN.to_be_bytes());
    record.extend(BLOCKED_TTL.to_be_bytes());
    record.extend((address.len() as u16).to_be_bytes());
    record.extend_from_slice(address);
    record
}

pub fn without_records(query: &Query, rcode: u8) -> Vec<u8> {
    let mut message = response(query, response_flags(query, rcode), &[]);
    if let Some(edns) = query.edns {
        write_u16(&mut message, 10, 1);
        message.extend(own_opt(edns.dnssec_ok, rcode >> 4));
    }
    message
}

fn truncated(query: &Query, rcode: u8, edns: Edns) -> Vec<u8> {
    let flags = response_flags(query, rcode) | FLAG_TRUNCATED;
    let mut message = response(query, flags, &[]);
    append_opt(&mut message, edns);
    message
}

pub fn fit_udp(query: &Query, reply: Vec<u8>) -> Vec<u8> {
    let limit = query.edns.map_or(UDP_PLAIN_SIZE, |edns| {
        edns.udp_size.clamp(UDP_PLAIN_SIZE, UDP_EDNS_SIZE)
    });
    if reply.len() <= usize::from(limit) {
        return reply;
    }
    let flags = read_u16(&reply, 2).unwrap_or_else(|| response_flags(query, NOERROR));
    let mut message = response(query, flags | FLAG_TRUNCATED, &[]);
    if let Some(edns) = query.edns {
        append_opt(&mut message, edns);
    }
    message
}
