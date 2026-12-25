//! Pure RFC 5246 / RFC 8446 TLS ClientHello (SNI + ALPN) & L7 protocol sniffer.

/// Parsed fields from an incoming TLS ClientHello handshake message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsClientHello {
    pub sni: Option<String>,
    pub alpn: Vec<String>,
}

/// Classification of an intercepted TCP stream's first bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedL7Protocol {
    Tls(TlsClientHello),
    Http2PriorKnowledge,
    Http1,
    Unknown,
}

const HTTP2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const HTTP1_METHOD_PREFIXES: &[&[u8]] = &[
    b"GET ",
    b"POST ",
    b"PUT ",
    b"DELETE ",
    b"HEAD ",
    b"PATCH ",
    b"OPTIONS ",
    b"CONNECT ",
];

/// Parse SNI (`0x0000`) and ALPN (`0x0010`) from a raw TLS record buffer.
/// Returns `Ok(None)` when more bytes are needed, `Ok(Some(_))` when complete,
/// or `Err(_)` if the bytes are not a valid TLS ClientHello record.
/// Incremental classification outcome for an incoming TCP stream prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolProbe {
    Matched(DetectedL7Protocol),
    NeedMoreBytes,
    DefinitelyUnknown,
}

pub fn parse_tls_client_hello(buf: &[u8]) -> Result<Option<TlsClientHello>, &'static str> {
    if buf.is_empty() {
        return Ok(None);
    }
    // TLS Handshake record type = 0x16, legacy version 0x03 0x00..=0x04.
    // Fail fast on invalid leading bytes instead of waiting for 5 bytes.
    if buf[0] != 0x16 || (buf.len() >= 2 && buf[1] != 0x03) || (buf.len() >= 3 && buf[2] > 0x04) {
        return Err("not a TLS handshake record");
    }
    if buf.len() < 5 {
        return Ok(None);
    }
    let record_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if !(4..=16384 + 2048).contains(&record_len) {
        return Err("invalid TLS record length");
    }
    if buf.len() < 5 + record_len {
        return Ok(None);
    }
    let body = &buf[5..5 + record_len];
    if body[0] != 0x01 {
        return Err("TLS handshake is not ClientHello");
    }
    let hs_len = ((body[1] as usize) << 16) | ((body[2] as usize) << 8) | (body[3] as usize);
    if body.len() < 4 + hs_len {
        // Fragmented ClientHello across multiple TLS records; wait for more if needed.
        return Ok(None);
    }
    let ch = &body[4..4 + hs_len];
    let mut pos = 0usize;

    // client_version (2) + random (32)
    if ch.len() < pos + 34 {
        return Err("truncated ClientHello version/random");
    }
    pos += 34;

    // session_id
    if ch.len() < pos + 1 {
        return Err("truncated ClientHello session_id len");
    }
    let sid_len = ch[pos] as usize;
    pos += 1;
    if ch.len() < pos + sid_len {
        return Err("truncated ClientHello session_id");
    }
    pos += sid_len;

    // cipher_suites
    if ch.len() < pos + 2 {
        return Err("truncated ClientHello cipher_suites len");
    }
    let cs_len = u16::from_be_bytes([ch[pos], ch[pos + 1]]) as usize;
    pos += 2;
    if cs_len == 0 || ch.len() < pos + cs_len {
        return Err("truncated ClientHello cipher_suites");
    }
    pos += cs_len;

    // compression_methods
    if ch.len() < pos + 1 {
        return Err("truncated ClientHello compression_methods len");
    }
    let comp_len = ch[pos] as usize;
    pos += 1;
    if ch.len() < pos + comp_len {
        return Err("truncated ClientHello compression_methods");
    }
    pos += comp_len;

    // Optional extensions block
    if pos == ch.len() {
        return Ok(Some(TlsClientHello {
            sni: None,
            alpn: Vec::new(),
        }));
    }
    if ch.len() < pos + 2 {
        return Err("truncated ClientHello extensions len");
    }
    let exts_len = u16::from_be_bytes([ch[pos], ch[pos + 1]]) as usize;
    pos += 2;
    if ch.len() < pos + exts_len {
        return Err("truncated ClientHello extensions");
    }
    let exts = &ch[pos..pos + exts_len];
    let mut epos = 0usize;
    let mut sni: Option<String> = None;
    let mut alpn: Vec<String> = Vec::new();

    while epos + 4 <= exts.len() {
        let ext_type = u16::from_be_bytes([exts[epos], exts[epos + 1]]);
        let ext_len = u16::from_be_bytes([exts[epos + 2], exts[epos + 3]]) as usize;
        epos += 4;
        if exts.len() < epos + ext_len {
            return Err("truncated TLS extension");
        }
        let data = &exts[epos..epos + ext_len];
        epos += ext_len;

        match ext_type {
            0x0000 => {
                // server_name list
                if data.len() >= 2 {
                    let list_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                    let mut p = 2usize;
                    let end = (2 + list_len).min(data.len());
                    while p + 3 <= end {
                        let name_type = data[p];
                        let name_len = u16::from_be_bytes([data[p + 1], data[p + 2]]) as usize;
                        p += 3;
                        if p + name_len <= end {
                            if name_type == 0x00 && sni.is_none() {
                                if let Ok(host) = std::str::from_utf8(&data[p..p + name_len]) {
                                    sni = Some(host.to_ascii_lowercase());
                                }
                            }
                            p += name_len;
                        } else {
                            break;
                        }
                    }
                }
            }
            0x0010 => {
                // ALPN protocol_name_list
                if data.len() >= 2 {
                    let list_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                    let mut p = 2usize;
                    let end = (2 + list_len).min(data.len());
                    while p < end {
                        let plen = data[p] as usize;
                        p += 1;
                        if plen > 0 && p + plen <= end {
                            if let Ok(proto) = std::str::from_utf8(&data[p..p + plen]) {
                                alpn.push(proto.to_owned());
                            }
                            p += plen;
                        } else {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(Some(TlsClientHello { sni, alpn }))
}

/// Incrementally probe an incoming byte prefix, distinguishing definitely
/// unsupported protocols (so callers fail fast on the first packet without
/// waiting for `PEEK_TIMEOUT`) from genuine partial prefixes.
pub fn probe_protocol(buf: &[u8]) -> ProtocolProbe {
    if buf.is_empty() {
        return ProtocolProbe::NeedMoreBytes;
    }
    if buf[0] == 0x16 {
        return match parse_tls_client_hello(buf) {
            Ok(Some(hello)) => ProtocolProbe::Matched(DetectedL7Protocol::Tls(hello)),
            Ok(None) => ProtocolProbe::NeedMoreBytes,
            Err(_) => ProtocolProbe::DefinitelyUnknown,
        };
    }
    let check_len = buf.len().min(HTTP2_CLIENT_PREFACE.len());
    if buf[..check_len] == HTTP2_CLIENT_PREFACE[..check_len] {
        return if buf.len() >= HTTP2_CLIENT_PREFACE.len() {
            ProtocolProbe::Matched(DetectedL7Protocol::Http2PriorKnowledge)
        } else {
            ProtocolProbe::NeedMoreBytes
        };
    }
    for prefix in HTTP1_METHOD_PREFIXES {
        if buf.len() >= prefix.len() && &buf[..prefix.len()] == *prefix {
            return ProtocolProbe::Matched(DetectedL7Protocol::Http1);
        }
        if buf.len() < prefix.len() && prefix.starts_with(buf) {
            return ProtocolProbe::NeedMoreBytes;
        }
    }
    ProtocolProbe::DefinitelyUnknown
}

/// Classify an incoming byte prefix into TLS, HTTP/2 prior knowledge (h2c),
/// HTTP/1.1, or Unknown. Returns `None` if additional bytes are required.
pub fn detect_protocol(buf: &[u8]) -> Option<DetectedL7Protocol> {
    match probe_protocol(buf) {
        ProtocolProbe::Matched(proto) => Some(proto),
        ProtocolProbe::DefinitelyUnknown => Some(DetectedL7Protocol::Unknown),
        ProtocolProbe::NeedMoreBytes => None,
    }
}
