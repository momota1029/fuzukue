//! Large PDF and TeX archive transfers use a JSON frame as a length header.
//! The next bytes belong to that document alone. A partial payload is a
//! connection failure, never an invitation to retry a save.
use super::{Pipe, Reply, Request};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub type Pdf = Transfer<false>;
pub type TexZip = Transfer<true>;

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Transfer<const ZIP: bool> {
    count: usize,
    #[serde(skip)]
    data: Vec<u8>,
}

impl<const ZIP: bool> std::fmt::Debug for Transfer<ZIP> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple(Self::KIND).field(&self.count).finish()
    }
}

impl<const ZIP: bool> Transfer<ZIP> {
    const KIND: &'static str = if ZIP { "TeX ZIP" } else { "PDF" };
    const SIGNATURE: &'static [u8] = if ZIP { b"PK\x03\x04" } else { b"%PDF-" };
    const LIMIT: usize = if ZIP {
        crate::TEX_ZIP_BYTES
    } else {
        crate::PDF_BYTES
    };

    pub fn new(data: Vec<u8>) -> Result<Self> {
        ensure!(
            data.len() <= Self::LIMIT && data.starts_with(Self::SIGNATURE),
            "Invalid {}",
            Self::KIND
        );
        Ok(Self {
            count: data.len(),
            data,
        })
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    fn send(&self, io: &mut impl Write) -> Result<()> {
        ensure!(
            self.data.len() == self.count && self.data.starts_with(Self::SIGNATURE),
            "Missing {} payload",
            Self::KIND
        );
        io.write_all(&self.data)?;
        io.flush()?;
        Ok(())
    }

    fn receive(&mut self, io: &mut impl Read) -> Result<()> {
        ensure!(
            (Self::SIGNATURE.len()..=Self::LIMIT).contains(&self.count),
            "Invalid {} length",
            Self::KIND
        );
        let mut data = Vec::new();
        io.take(self.count as u64).read_to_end(&mut data)?;
        ensure!(
            data.len() == self.count && data.starts_with(Self::SIGNATURE),
            "Truncated or invalid {}",
            Self::KIND
        );
        self.data = data;
        Ok(())
    }
}

pub(super) fn request_body(io: &mut Pipe, mut request: Request) -> Result<Request> {
    if let Request::WritePdf { path, bytes, .. } = &mut request {
        ensure!(
            path.to_ascii_lowercase().ends_with(".pdf"),
            "Invalid PDF name"
        );
        bytes.receive(io)?;
    } else if let Request::WriteTexZip { path, bytes, .. } = &mut request {
        ensure!(
            path.to_ascii_lowercase().ends_with(".zip"),
            "Invalid TeX ZIP name"
        );
        bytes.receive(io)?;
    }
    Ok(request)
}

pub fn read_request(io: &mut Pipe) -> Result<Request> {
    let header = super::read(io)?;
    request_body(io, header)
}

pub fn write_reply(io: &mut Pipe, reply: &Reply) -> Result<()> {
    super::write(io, reply)?;
    if let Reply::ExportPdf { bytes } = reply {
        bytes.send(io)?;
    } else if let Reply::ExportTexZip { bytes } = reply {
        bytes.send(io)?;
    }
    Ok(())
}

pub(super) fn exchange(io: &mut Pipe, request: &Request) -> Result<Reply> {
    super::write(io, request)?;
    if let Request::WritePdf { bytes, .. } = request {
        bytes.send(io)?;
    } else if let Request::WriteTexZip { bytes, .. } = request {
        bytes.send(io)?;
    }
    let mut reply: Reply = super::read(io)?;
    if let Reply::ExportPdf { bytes } = &mut reply {
        ensure!(
            matches!(request, Request::Export { format, .. } if format == "pdf"),
            "Unexpected PDF"
        );
        bytes.receive(io)?;
    } else if let Reply::ExportTexZip { bytes } = &mut reply {
        ensure!(
            matches!(request, Request::Export { format, .. } if format == "zip"),
            "Unexpected TeX ZIP"
        );
        bytes.receive(io)?;
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn header_contains_only_a_byte_count_and_payload_stops_before_next_frame() -> Result<()> {
        let data = b"%PDF-\n\0\xff{\"result\":\"error\"}";
        let pdf = Pdf::new(data.to_vec())?;
        let header = serde_json::to_vec(&pdf)?;
        assert_eq!(header, data.len().to_string().as_bytes());
        let mut raw = Vec::new();
        pdf.send(&mut raw)?;
        raw.extend_from_slice(b"next");
        let mut reader = raw.as_slice();
        let mut received: Pdf = serde_json::from_slice(&header)?;
        received.receive(&mut reader)?;
        assert_eq!(received.into_bytes(), data);
        assert_eq!(reader, b"next");
        Ok(())
    }

    #[test]
    fn invalid_lengths_fail_before_reading_and_partial_files_never_escape() {
        for count in [0, 4, crate::PDF_BYTES + 1, usize::MAX] {
            let mut reader = Cursor::new(b"%PDF-");
            let mut pdf = Pdf {
                count,
                data: vec![],
            };
            assert!(pdf.receive(&mut reader).is_err());
            assert_eq!(reader.position(), 0);
        }
        for mut data in [b"%PDF-".as_slice(), b"not-pdf"] {
            let mut pdf = Pdf {
                count: 7,
                data: vec![],
            };
            assert!(pdf.receive(&mut data).is_err());
            assert!(pdf.into_bytes().is_empty());
        }
    }

    #[test]
    fn archive_payloads_cannot_be_mistaken_for_pdf_or_the_following_frame() -> Result<()> {
        let data = b"PK\x03\x04abc\0tail";
        assert!(Pdf::new(data.to_vec()).is_err());
        assert!(TexZip::new(b"%PDF-1.7".to_vec()).is_err());
        let zip = TexZip::new(data.to_vec())?;
        let mut bytes = Vec::new();
        zip.send(&mut bytes)?;
        bytes.extend_from_slice(b"next");
        let mut header: TexZip = serde_json::from_slice(&serde_json::to_vec(&zip)?)?;
        let mut incoming = bytes.as_slice();
        header.receive(&mut incoming)?;
        assert_eq!(header.into_bytes(), data);
        assert_eq!(incoming, b"next");
        Ok(())
    }

    #[test]
    fn the_same_connection_handles_both_directions_and_the_next_message() -> Result<()> {
        use crate::wire::{next_request, Endpoint};
        let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut client = Endpoint::new(socket.local_addr()?, None)?.book_connection();
        let data = b"%PDF-1.7\n\0\r\n\xff\n%%EOF\n";
        let server = std::thread::spawn(move || -> Result<()> {
            let (stream, _) = socket.accept()?;
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut io: Pipe = Box::new(stream);
            let Request::WritePdf { bytes, .. } = read_request(&mut io)? else {
                panic!("expected binary upload");
            };
            assert_eq!(bytes.into_bytes(), data);
            write_reply(&mut io, &Reply::Accepted)?;
            assert!(matches!(next_request(&mut io)?, Request::Export { .. }));
            write_reply(
                &mut io,
                &Reply::ExportPdf {
                    bytes: Pdf::new(data.to_vec())?,
                },
            )?;
            let Request::WritePdf { bytes, .. } = next_request(&mut io)? else {
                panic!("expected subsequent upload");
            };
            assert_eq!(bytes.into_bytes(), data);
            write_reply(&mut io, &Reply::Conflict)
        });
        let upload = || Request::WritePdf {
            path: "paper/a.pdf".into(),
            base: None,
            bytes: Pdf::new(data.to_vec()).unwrap(),
        };
        assert!(matches!(client.call(upload())?, Reply::Accepted));
        let request = Request::Export {
            file: "a.yu".into(),
            base: "a".into(),
            inputs: "b".into(),
            format: "pdf".into(),
        };
        let Reply::ExportPdf { bytes } = client.call(request)? else {
            panic!("expected binary download");
        };
        assert_eq!(bytes.into_bytes(), data);
        assert!(matches!(client.call(upload())?, Reply::Conflict));
        server.join().unwrap()
    }
}
